// Pure Canvas2D Round 33 Cinematic Director's View (电影视图) Differentiation Engine:
// Distinguishes Cinematic View (`body.pixel-world-focus-active`) from Normal View
// (`普通视图` Tactical Cartography Workbench) across 4 visual & density layers:
// 1. Volumetric Chiaroscuro Theater Spotlight & Deep-Space Ion-Dust Parallax:
//    Projects warm-gold & cyan/crimson radial key-light cones onto the Hero Protagonist
//    and Primary Drama Target while gently attenuating peripheral background noise.
// 2. Cartographic Decluttering:
//    Retires left/top `km` engineering ruler boxes & `Locked X, Y` CAD coordinate box
//    in Cinematic View unless actively cursor-probing, opening clean theater margins.
// 3. Curved Quadratic Bézier Director's Narrative Command Arc:
//    Bridges the Active Command Hero Rover to the Primary Crisis / Discovery Target
//    with an animated golden-cyan trajectory arc and bilingual vector callout.
// 4. 2.39:1 Anamorphic Scope Vignette, Optical Finder Corner Reticles & Cinema Slate:
//    Frames the viewport with subtle cinema matte gradients, optical corner brackets,
//    and a diegetic Cinema Scope / Pure Theater lens watermark.

import { resolveEffectiveSpatialCrises } from "./pixel_world_beacons_crises.js";
import { toCanvasPoint } from "./pixel_world_hotspot_projection.js";
import {
  isDepotDegraded,
  resolveCanvasRightSafeLimit,
} from "./pixel_world_tactical_units.js";
import { drawGlassmorphicPlaqueSurface } from "./pixel_world_visual_craft.js";
import { resolveSemanticZoomProfile } from "./pixel_world_zoom_lod.js";

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

export function isCinematicFocusModeActive(renderState = null) {
  if (typeof renderState?.cinematic_focus_mode === "boolean") {
    return renderState.cinematic_focus_mode;
  }
  if (typeof document !== "undefined") {
    return document.body?.classList?.contains?.("pixel-world-focus-active") === true;
  }
  return false;
}

export function isCinematicPureTheaterActive(renderState = null) {
  if (typeof renderState?.cinematic_maximized === "boolean") {
    return renderState.cinematic_maximized;
  }
  if (typeof document !== "undefined") {
    return document.body?.classList?.contains?.("pixel-world-focus-maximized") === true;
  }
  return false;
}

export function shouldShowEngineeringAxesInView(
  renderState,
  pointerPoint = null,
  hoverSelection = null,
) {
  if (!isCinematicFocusModeActive(renderState)) return true;
  const activeCursorProbe = Boolean(
    pointerPoint || (hoverSelection && hoverSelection.kind !== "hotspot"),
  );
  return activeCursorProbe;
}

function formatArcDistanceKm(posA, posB) {
  if (!posA || !posB) return "";
  const meters = Math.hypot(
    Number(posB.x_cm) - Number(posA.x_cm),
    Number(posB.y_cm) - Number(posA.y_cm),
  ) / 100;
  if (!Number.isFinite(meters) || meters < 80) return "";
  return meters >= 1000
    ? `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(meters)} m`;
}

export function resolveCinematicHeroTarget(renderState) {
  const agents = renderState?.agents || [];
  const locations = renderState?.locations || [];
  const activeId = String(renderState?.commercial_surface?.active_agent_id || "").trim();
  if (activeId) {
    const heroAg = agents.find((a) => a?.id === activeId);
    if (heroAg?.pos) return { kind: "agent", id: heroAg.id, pos: heroAg.pos, entity: heroAg };
  }
  const sel = renderState?.selection;
  if (sel?.kind === "agent") {
    const selAg = agents.find((a) => a?.id === sel.id);
    if (selAg?.pos) return { kind: "agent", id: selAg.id, pos: selAg.pos, entity: selAg };
  }
  if (agents[0]?.pos) {
    return { kind: "agent", id: agents[0].id, pos: agents[0].pos, entity: agents[0] };
  }
  if (sel?.kind === "location") {
    const selLoc = locations.find((l) => l?.id === sel.id);
    if (selLoc?.pos) return { kind: "location", id: selLoc.id, pos: selLoc.pos, entity: selLoc };
  }
  if (locations[0]?.pos) {
    return { kind: "location", id: locations[0].id, pos: locations[0].pos, entity: locations[0] };
  }
  return null;
}

export function resolveCinematicCrisisOrGoalTarget(renderState, hero = null) {
  const crises = resolveEffectiveSpatialCrises(renderState);
  const activeCrisis = crises.find((c) => !String(c?.phase || "").toLowerCase().includes("forecast")) || crises[0];
  if (activeCrisis?.pos) {
    return {
      kind: "spatial_crisis",
      id: activeCrisis.id,
      pos: activeCrisis.pos,
      isCrisis: true,
    };
  }

  const hotspots = renderState?.visual_hotspots || [];
  const blockerHs = hotspots.find((h) => h?.kind === "blocker" && h?.pos);
  if (blockerHs) {
    return { kind: "hotspot", id: blockerHs.id, pos: blockerHs.pos, isCrisis: true };
  }

  const depots = renderState?.micro_depot_facilities || [];
  const locations = renderState?.locations || [];
  const degradedDepot = depots.find((d) => isDepotDegraded(d) && d?.pos);
  if (degradedDepot) {
    const locId = degradedDepot.location_id || degradedDepot.locationId;
    const hub = locations.find((l) => l?.id === locId);
    return {
      kind: hub ? "location" : "depot",
      id: hub?.id || degradedDepot.id,
      pos: hub?.pos || degradedDepot.pos,
      isCrisis: true,
    };
  }

  const goalHs = hotspots.find((h) => h?.pos);
  if (goalHs) {
    return { kind: "hotspot", id: goalHs.id, pos: goalHs.pos, isCrisis: false };
  }

  // Early Pioneer / Peaceful exploration: target nearest high-value mineral vein
  const fragments = (renderState?.fragment_terrain || []).filter((f) => f?.pos);
  if (fragments.length > 0) {
    const refPos = hero?.pos || locations[0]?.pos;
    const sorted = [...fragments].sort((a, b) => {
      if (!refPos) return 0;
      const da = Math.hypot(Number(a.pos.x_cm) - Number(refPos.x_cm), Number(a.pos.y_cm) - Number(refPos.y_cm));
      const db = Math.hypot(Number(b.pos.x_cm) - Number(refPos.x_cm), Number(b.pos.y_cm) - Number(refPos.y_cm));
      return da - db;
    });
    return { kind: "fragment", id: sorted[0].id, pos: sorted[0].pos, isCrisis: false };
  }

  return null;
}

export function resolveCinematicDramaAnchors(renderState, width, height, cameraState) {
  const bounds = renderState?.world_bounds;
  if (!bounds) return null;
  const hero = resolveCinematicHeroTarget(renderState);
  const target = resolveCinematicCrisisOrGoalTarget(renderState, hero);
  const heroPt = hero?.pos ? toCanvasPoint(hero.pos, bounds, width, height, cameraState) : null;
  const targetPt = target?.pos ? toCanvasPoint(target.pos, bounds, width, height, cameraState) : null;

  const sel = renderState?.selection;
  let selPos = null;
  if (sel?.kind === "location") {
    selPos = (renderState?.locations || []).find((l) => l?.id === sel.id)?.pos || null;
  } else if (sel?.kind === "agent") {
    selPos = (renderState?.agents || []).find((a) => a?.id === sel.id)?.pos || null;
  }
  const selPt = selPos ? toCanvasPoint(selPos, bounds, width, height, cameraState) : null;

  return {
    hero,
    heroPt,
    target,
    targetPt,
    selPt,
    distLabel: hero?.pos && target?.pos ? formatArcDistanceKm(hero.pos, target.pos) : "",
  };
}

export function drawCinematicStarlightAndChiaroscuro(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
) {
  if (!isCinematicFocusModeActive(renderState)) return { dustMotes: 0, keyLights: 0 };

  let dustMotes = 0;
  let keyLights = 0;

  if (typeof context.save === "function") context.save();

  // 1. Deep-space drifting orbital ion-dust parallax motes
  if (typeof context.fillRect === "function") {
    const panX = Number(cameraState?.pan_x_px) || 0;
    const panY = Number(cameraState?.pan_y_px) || 0;
    for (let i = 0; i < 28; i += 1) {
      const layer = (i % 3) + 1;
      const parallax = 0.12 * layer;
      const driftX = (animationMs / (240 - layer * 35)) * (i % 2 === 0 ? 1 : -0.7);
      const driftY = Math.sin((animationMs / 3200) + i * 1.37) * 6;
      const rawX = ((i * 197 + 83) + panX * parallax + driftX) % width;
      const rawY = ((i * 131 + 61) + panY * parallax + driftY) % height;
      const x = rawX < 0 ? rawX + width : rawX;
      const y = rawY < 0 ? rawY + height : rawY;
      const twinkle = 0.14 + 0.16 * (0.5 + 0.5 * Math.sin((animationMs / 1100) + i * 2.1));
      context.fillStyle = i % 4 === 0
        ? `rgba(253, 224, 71, ${twinkle.toFixed(2)})`
        : i % 3 === 0
          ? `rgba(94, 234, 212, ${twinkle.toFixed(2)})`
          : `rgba(125, 211, 252, ${twinkle.toFixed(2)})`;
      const sz = layer === 3 ? 2.1 : 1.5;
      context.fillRect(Math.round(x), Math.round(y), sz, sz);
      dustMotes += 1;
    }
  }

  // 2. Volumetric Chiaroscuro Theater Key-Light Cones on Hero, Selection & Drama Target
  const anchors = resolveCinematicDramaAnchors(renderState, width, height, cameraState);
  if (
    anchors
    && typeof context.createRadialGradient === "function"
    && typeof context.arc === "function"
    && typeof context.fill === "function"
  ) {
    const profile = resolveSemanticZoomProfile(cameraState);
    const baseR = clamp(185 * Math.sqrt(profile.zoom), 150, 310);

    const primarySpot = anchors.heroPt || anchors.selPt;
    if (primarySpot) {
      const gHero = context.createRadialGradient(
        primarySpot.x,
        primarySpot.y,
        12,
        primarySpot.x,
        primarySpot.y,
        baseR,
      );
      gHero.addColorStop(0, "rgba(56, 189, 248, 0.115)");
      gHero.addColorStop(0.45, "rgba(250, 204, 21, 0.048)");
      gHero.addColorStop(1, "rgba(3, 8, 15, 0)");
      context.fillStyle = gHero;
      context.beginPath();
      context.arc(primarySpot.x, primarySpot.y, baseR, 0, Math.PI * 2);
      context.fill();
      keyLights += 1;
    }

    if (
      anchors.selPt
      && primarySpot
      && Math.hypot(anchors.selPt.x - primarySpot.x, anchors.selPt.y - primarySpot.y) > 95
    ) {
      const rSel = baseR * 0.85;
      const gSel = context.createRadialGradient(
        anchors.selPt.x,
        anchors.selPt.y,
        10,
        anchors.selPt.x,
        anchors.selPt.y,
        rSel,
      );
      gSel.addColorStop(0, "rgba(250, 204, 21, 0.085)");
      gSel.addColorStop(0.55, "rgba(52, 211, 153, 0.032)");
      gSel.addColorStop(1, "rgba(3, 8, 15, 0)");
      context.fillStyle = gSel;
      context.beginPath();
      context.arc(anchors.selPt.x, anchors.selPt.y, rSel, 0, Math.PI * 2);
      context.fill();
      keyLights += 1;
    }

    if (
      anchors.targetPt
      && (!primarySpot || Math.hypot(anchors.targetPt.x - primarySpot.x, anchors.targetPt.y - primarySpot.y) > 70)
    ) {
      const rTarget = baseR * 0.92;
      const gTarget = context.createRadialGradient(
        anchors.targetPt.x,
        anchors.targetPt.y,
        10,
        anchors.targetPt.x,
        anchors.targetPt.y,
        rTarget,
      );
      if (anchors.target?.isCrisis) {
        gTarget.addColorStop(0, "rgba(249, 115, 22, 0.12)");
        gTarget.addColorStop(0.5, "rgba(239, 68, 68, 0.048)");
      } else {
        gTarget.addColorStop(0, "rgba(94, 234, 212, 0.095)");
        gTarget.addColorStop(0.5, "rgba(56, 189, 248, 0.038)");
      }
      gTarget.addColorStop(1, "rgba(3, 8, 15, 0)");
      context.fillStyle = gTarget;
      context.beginPath();
      context.arc(anchors.targetPt.x, anchors.targetPt.y, rTarget, 0, Math.PI * 2);
      context.fill();
      keyLights += 1;
    }
  }

  if (typeof context.restore === "function") context.restore();
  return { dustMotes, keyLights };
}

function evalQuadPoint(p0, pc, p1, t) {
  const mt = 1 - t;
  return {
    x: mt * mt * p0.x + 2 * mt * t * pc.x + t * t * p1.x,
    y: mt * mt * p0.y + 2 * mt * t * pc.y + t * t * p1.y,
  };
}

function evalQuadTangent(p0, pc, p1, t) {
  const dx = 2 * (1 - t) * (pc.x - p0.x) + 2 * t * (p1.x - pc.x);
  const dy = 2 * (1 - t) * (pc.y - p0.y) + 2 * t * (p1.y - pc.y);
  const len = Math.hypot(dx, dy) || 1;
  return { ux: dx / len, uy: dy / len };
}

export function drawCinematicNarrativeCommandArc(
  context,
  renderState,
  width,
  height,
  cameraState,
  animationMs = 0,
  isZh = false,
) {
  if (!isCinematicFocusModeActive(renderState)) return false;
  if (typeof context.moveTo !== "function" || typeof context.quadraticCurveTo !== "function") {
    return false;
  }

  const anchors = resolveCinematicDramaAnchors(renderState, width, height, cameraState);
  if (!anchors?.heroPt || !anchors?.targetPt) return false;

  const p0 = anchors.heroPt;
  const p1 = anchors.targetPt;
  const dx = p1.x - p0.x;
  const dy = p1.y - p0.y;
  const span = Math.hypot(dx, dy);
  if (span < 86 || span > width * 1.15) return false;

  const rightSafe = resolveCanvasRightSafeLimit(width);
  const midX = (p0.x + p1.x) * 0.5;
  const midY = (p0.y + p1.y) * 0.5;
  // Arch upward toward the cosmic canopy so the narrative arc separates cleanly from straight ground routes
  const lift = clamp(span * 0.22, 42, 118);
  const perpSign = dy * dx > 0 ? -1 : -1;
  const norm = span || 1;
  let nx = (-dy / norm) * perpSign;
  let ny = (dx / norm) * perpSign;
  if (ny > -0.15) {
    nx = -nx;
    ny = -Math.abs(ny) - 0.35;
  }
  const nLen = Math.hypot(nx, ny) || 1;
  const pc = {
    x: midX + (nx / nLen) * lift,
    y: Math.max(126, midY + (ny / nLen) * lift),
  };

  const isCrisis = Boolean(anchors.target?.isCrisis);
  if (typeof context.save === "function") context.save();

  // Layer 1: Wide volumetric narrative light ribbon
  context.beginPath();
  context.moveTo(p0.x, p0.y);
  context.quadraticCurveTo(pc.x, pc.y, p1.x, p1.y);
  context.strokeStyle = isCrisis
    ? "rgba(251, 191, 36, 0.16)"
    : "rgba(56, 189, 248, 0.16)";
  context.lineWidth = 6.5;
  context.stroke();

  // Layer 2: Crisp animated optical trajectory filament
  if (typeof context.setLineDash === "function") {
    context.setLineDash([7, 4.5]);
    if (typeof context.lineDashOffset === "number") {
      context.lineDashOffset = -((animationMs / 48) % 23);
    }
  }
  context.beginPath();
  context.moveTo(p0.x, p0.y);
  context.quadraticCurveTo(pc.x, pc.y, p1.x, p1.y);
  context.strokeStyle = isCrisis
    ? "rgba(253, 224, 71, 0.84)"
    : "rgba(125, 211, 252, 0.82)";
  context.lineWidth = 1.65;
  context.stroke();
  if (typeof context.setLineDash === "function") context.setLineDash([]);

  // Layer 3: Gliding directional chevron pulses along the quadratic Bézier arc
  for (const seed of [0, 0.5]) {
    const t = 0.12 + (((animationMs / 2300) + seed) % 1) * 0.76;
    const pt = evalQuadPoint(p0, pc, p1, t);
    const { ux, uy } = evalQuadTangent(p0, pc, p1, t);
    const px = -uy;
    const py = ux;
    const w = 4.6;
    context.beginPath();
    context.moveTo(pt.x - ux * w + px * (w * 0.75), pt.y - uy * w + py * (w * 0.75));
    context.lineTo(pt.x + ux * (w * 0.7), pt.y + uy * (w * 0.7));
    context.lineTo(pt.x - ux * w - px * (w * 0.75), pt.y - uy * w - py * (w * 0.75));
    context.strokeStyle = isCrisis ? "#fef9c3" : "#e0f2fe";
    context.lineWidth = 1.85;
    context.stroke();
  }

  // Layer 4: Sleek Glassmorphic Director Vector Callout perched near curve apex
  const apex = evalQuadPoint(p0, pc, p1, 0.5);
  if (
    typeof context.fillText === "function"
    && apex.x >= 110
    && apex.x <= rightSafe - 90
    && apex.y >= 122
    && apex.y <= height - 115
  ) {
    const prefix = isCrisis
      ? (isZh ? "★ 支援航向" : "★ Relief Vector")
      : (isZh ? "★ 采掘航向" : "★ Harvest Vector");
    const text = anchors.distLabel ? `${prefix} · ${anchors.distLabel}` : prefix;
    context.font = "700 10px 'JetBrains Mono', 'Noto Sans SC', system-ui, sans-serif";
    const tw = typeof context.measureText === "function" ? context.measureText(text).width : text.length * 6.2;
    const bw = Math.ceil(tw + 16);
    const bh = 18.5;
    const bx = Math.round(clamp(apex.x - bw / 2, 24, Math.max(24, rightSafe - bw - 8)));
    const by = Math.round(apex.y - bh - 5);

    drawGlassmorphicPlaqueSurface(context, bx, by, bw, bh, {
      bgColor: isCrisis ? "rgba(32, 20, 8, 0.9)" : "rgba(7, 22, 34, 0.9)",
      topTint: isCrisis ? "rgba(56, 35, 11, 0.92)" : "rgba(14, 42, 62, 0.92)",
      bottomTint: "rgba(5, 12, 20, 0.94)",
      borderColor: isCrisis ? "rgba(250, 204, 21, 0.72)" : "rgba(56, 189, 248, 0.68)",
      accentColor: isCrisis ? "#fbbf24" : "#38bdf8",
      cut: 3.5,
      isFocused: false,
    });
    context.fillStyle = isCrisis ? "#fef08a" : "#bae6fd";
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(text, bx + 8.5, by + bh / 2 + 0.4);
  }

  if (typeof context.restore === "function") context.restore();
  return true;
}

export function drawCinematicAnamorphicScopeOverlay(
  context,
  renderState,
  width,
  height,
  cameraState,
  stageInfo,
  isZh = false,
  pointerPoint = null,
  hoverSelection = null,
) {
  if (!isCinematicFocusModeActive(renderState)) return false;
  const pureTheater = isCinematicPureTheaterActive(renderState);

  if (typeof context.save === "function") context.save();

  // 1. Subtle Anamorphic Widescreen Top/Bottom Cinema Matte & Edge Vignette
  if (typeof context.createLinearGradient === "function" && typeof context.fillRect === "function") {
    const topH = pureTheater ? 64 : 52;
    const gTop = context.createLinearGradient(0, 0, 0, topH);
    gTop.addColorStop(0, "rgba(2, 6, 12, 0.56)");
    gTop.addColorStop(1, "rgba(2, 6, 12, 0)");
    context.fillStyle = gTop;
    context.fillRect(0, 0, width, topH);

    const botH = pureTheater ? 68 : 54;
    const gBot = context.createLinearGradient(0, height - botH, 0, height);
    gBot.addColorStop(0, "rgba(2, 6, 12, 0)");
    gBot.addColorStop(1, "rgba(2, 6, 12, 0.6)");
    context.fillStyle = gBot;
    context.fillRect(0, height - botH, width, botH);
  }

  if (typeof context.createLinearGradient === "function" && typeof context.fillRect === "function") {
    const sideW = Math.min(140, Math.round(width * 0.1));
    const sideAlpha = pureTheater ? "rgba(2, 6, 13, 0.44)" : "rgba(2, 6, 13, 0.32)";
    const gLeft = context.createLinearGradient(0, 0, sideW, 0);
    gLeft.addColorStop(0, sideAlpha);
    gLeft.addColorStop(1, "rgba(2, 6, 13, 0)");
    context.fillStyle = gLeft;
    context.fillRect(0, 0, sideW, height);

    const gRight = context.createLinearGradient(width - sideW, 0, width, 0);
    gRight.addColorStop(0, "rgba(2, 6, 13, 0)");
    gRight.addColorStop(1, sideAlpha);
    context.fillStyle = gRight;
    context.fillRect(width - sideW, 0, sideW, height);
  }

  // 2. Precision Anamorphic 2.39:1 Optical Viewfinder Corner Reticles
  const rightSafe = pureTheater ? width - 22 : resolveCanvasRightSafeLimit(width) - 10;
  const xL = 18;
  const xR = Math.max(240, rightSafe);
  const yT = 104;
  const yB = height - 68;
  const arm = 15;
  if (typeof context.moveTo === "function" && typeof context.lineTo === "function") {
    context.strokeStyle = pureTheater ? "rgba(250, 204, 21, 0.44)" : "rgba(94, 234, 212, 0.34)";
    context.lineWidth = 1.25;
    context.beginPath();
    // Top-left
    context.moveTo(xL, yT + arm);
    context.lineTo(xL, yT);
    context.lineTo(xL + arm, yT);
    // Top-right
    context.moveTo(xR - arm, yT);
    context.lineTo(xR, yT);
    context.lineTo(xR, yT + arm);
    // Bottom-left
    context.moveTo(xL, yB - arm);
    context.lineTo(xL, yB);
    context.lineTo(xL + arm, yB);
    // Bottom-right
    context.moveTo(xR - arm, yB);
    context.lineTo(xR, yB);
    context.lineTo(xR, yB - arm);
    context.stroke();
  }

  // 3. Diegetic Cinema Scope / Pure Theater Lens Slate (docks cleanly below Vernier Scale HUD,
  //    replacing Normal View's utilitarian `Locked X, Y` CAD coordinate box!)
  if (!shouldShowEngineeringAxesInView(renderState, pointerPoint, hoverSelection) && typeof context.fillText === "function" && typeof context.fillRect === "function") {
    const zoom = clamp(Number(cameraState?.zoom) || 1, 0.5, 3.5);
    const lensStr = `${zoom.toFixed(2).replace(/0$/, "")}×`;
    const stName = stageInfo?.upperLabel || (isZh ? "星际剧场" : "ORBITAL");
    const slateLabel = pureTheater
      ? (isZh ? `● 纯净剧场 · ${stName} · 镜头 ${lensStr}` : `● PURE THEATER · ${stName} · LENS ${lensStr}`)
      : (isZh ? `● 电影画幅 · ${stName} · 焦点叙事` : `● CINEMA SCOPE · ${stName} · HERO FOCUS`);

    context.font = "700 9.8px 'JetBrains Mono', 'Noto Sans SC', system-ui, monospace";
    const tw = typeof context.measureText === "function" ? context.measureText(slateLabel).width : slateLabel.length * 6;
    const bw = Math.ceil(tw + 16);
    const bh = 20;
    const bx = 24;
    const by = 130;

    context.fillStyle = pureTheater ? "rgba(28, 19, 8, 0.88)" : "rgba(6, 18, 28, 0.86)";
    context.fillRect(bx, by, bw, bh);
    if (typeof context.strokeRect === "function") {
      context.strokeStyle = pureTheater ? "rgba(250, 204, 21, 0.54)" : "rgba(56, 189, 248, 0.48)";
      context.lineWidth = 1;
      context.strokeRect(bx + 0.5, by + 0.5, bw - 1, bh - 1);
    }
    context.fillStyle = pureTheater ? "#fbbf24" : "#38bdf8";
    context.fillRect(bx, by, 2.4, bh);
    context.fillStyle = pureTheater ? "#fef3c7" : "#bae6fd";
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.fillText(slateLabel, bx + 8.5, by + bh / 2 + 0.4);
  }

  if (typeof context.restore === "function") context.restore();
  return true;
}
