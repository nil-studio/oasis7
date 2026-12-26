import { WorldFeedPanel } from "./world_feed_panel.jsx";
import { resolveAsyncReliefEchoes } from "./cliffhanger_relief_model.js";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
} from "./pixel_world_identity.js";
import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
} from "./pixel_world_beacons_crises.js";

function isZhLocale(locale) {
  const raw = typeof locale === "function" ? locale() : locale;
  return String(raw || "").trim().toLowerCase().startsWith("zh");
}

function resolveEventAnchorEntity(core, event, locale) {
  const rawId = String(event?.major_event?.world_anchor?.entity_id || event?.entity_id || "").trim();
  if (!rawId) return null;
  const collections = core?.entityCollections?.() || {};
  const isZh = isZhLocale(locale);
  const loc = (collections.locations || []).find((entry) => entry.id === rawId);
  if (loc) {
    return { kind: "location", id: loc.id, label: pixelWorldReadableLocationLabel(loc, loc.id, isZh) };
  }
  const agent = (collections.agents || []).find((entry) => entry.id === rawId);
  if (agent) {
    return { kind: "agent", id: agent.id, label: pixelWorldReadableAgentLabel(agent, agent.id, isZh) };
  }
  const mod = (collections.moduleVisualEntities || []).find((entry) => entry.id === rawId);
  if (mod) {
    return { kind: "module_visual", id: mod.id, label: pixelWorldReadableModuleLabel(mod, mod.id, isZh) };
  }
  const crisis = (collections.spatialCrises || []).find((entry) => entry.id === rawId);
  if (crisis) {
    return { kind: "spatial_crisis", id: crisis.id, label: describeSpatialCrisisSummary(crisis, isZh).name };
  }
  const beacon = (collections.siteBeacons || []).find((entry) => entry.id === rawId);
  if (beacon) {
    return { kind: "site_beacon", id: beacon.id, label: beacon.label || describeSiteBeaconSummary(beacon, isZh).chip };
  }
  return null;
}

export function WorldFeedSurface({ core, locale, tr, onReloadSnapshot, onRetryFeed, observeState }) {
  const feed = () => {
    observeState?.();
    return core.state.worldFeed;
  };
  const gameplay = () => {
    observeState?.();
    return core?.state?.snapshot?.player_gameplay || null;
  };
  const reliefEchoes = () => {
    const loc = typeof locale === "function" ? locale() : locale;
    return resolveAsyncReliefEchoes(gameplay(), loc);
  };
  const sectorSupplyIndex = () =>
    gameplay()?.sector_supply_index
    || gameplay()?.commercial_surface?.sector_supply_index
    || feed()?.sector_supply_index
    || [];
  const corridorDepotPlaques = () =>
    gameplay()?.corridor_depot_plaques
    || gameplay()?.commercial_surface?.corridor_depot_plaques
    || feed()?.corridor_depot_plaques
    || [];
  const resolveSiteLabel = (siteId) => {
    const id = String(siteId || "").trim();
    if (!id) return "";
    const collections = core?.entityCollections?.() || {};
    const loc = (collections.locations || []).find((entry) => entry.id === id)
      || core?.state?.snapshot?.model?.locations?.[id];
    return loc ? pixelWorldReadableLocationLabel(loc, id, isZhLocale(locale)) : "";
  };
  const retryFeed = () => {
    if (typeof onRetryFeed === "function") {
      return onRetryFeed();
    }
    return core?.requestWorldFeed?.({ cursor: null });
  };

  return (
    <WorldFeedPanel
      feed={feed}
      reliefEchoes={reliefEchoes}
      sectorSupplyIndex={sectorSupplyIndex}
      corridorDepotPlaques={corridorDepotPlaques}
      resolveSiteLabel={resolveSiteLabel}
      locale={locale}
      tr={tr}
      onReloadSnapshot={onReloadSnapshot}
      onRetryFeed={retryFeed}
      resolveModuleVisualEntity={(event) => {
        observeState?.();
        return core?.entityCollections?.().moduleVisualEntities.find((entry) => entry.id === event?.module_visual_entity_id) || null;
      }}
      onFocusModule={(event) => {
        const applied = core?.focusModuleFromEvent?.(event);
        if (applied?.kind === "module_visual") {
          focusViewerPanel("viewer-details-panel");
        }
        return applied;
      }}
      resolveAnchorEntity={(event) => {
        observeState?.();
        return resolveEventAnchorEntity(core, event, locale);
      }}
      onFocusAnchorEntity={(event) => {
        const anchor = resolveEventAnchorEntity(core, event, locale);
        if (!anchor) return null;
        const applied = core?.applySelection
          ? core.applySelection({ kind: anchor.kind, id: anchor.id })
          : core?.select?.({ kind: anchor.kind, id: anchor.id });
        if (anchor.kind === "module_visual" || anchor.kind === "spatial_crisis" || anchor.kind === "site_beacon") {
          focusViewerPanel("viewer-details-panel");
        }
        return applied;
      }}
      onPanStageToEntity={(ref) => {
        if (!ref?.kind || !ref?.id || typeof window === "undefined") return;
        const collections = core?.entityCollections?.() || {};
        let pos = null;
        if (ref.kind === "location") {
          pos = (collections.locations || []).find((l) => l.id === ref.id)?.pos || null;
        } else if (ref.kind === "agent") {
          pos = (collections.agents || []).find((a) => a.id === ref.id)?.pos || null;
        } else if (ref.kind === "module_visual") {
          const m = (collections.moduleVisualEntities || []).find((e) => e.id === ref.id);
          pos = m?.pos || m?.anchor?.data?.pos || null;
        } else if (ref.kind === "spatial_crisis") {
          pos = (collections.spatialCrises || []).find((c) => c.id === ref.id)?.pos || null;
        } else if (ref.kind === "site_beacon") {
          pos = (collections.siteBeacons || []).find((b) => b.id === ref.id)?.pos || null;
        }
        const detail = pos ? { ref, pos } : { kind: ref.kind, id: ref.id };
        window.dispatchEvent(new CustomEvent("oasis7:pixel-world-pan-to-entity", { detail }));
      }}
    />
  );
}
