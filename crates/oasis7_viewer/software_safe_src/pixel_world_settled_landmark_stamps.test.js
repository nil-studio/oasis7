import { describe, expect, it } from "vitest";
import {
  CRITICAL_DURABILITY_WEAR_PPM,
  SETTLED_LANDMARK_STAMP_BITS,
  deriveSettledLandmarkStampBits,
  describeSettledLandmarkStamps,
  encodePixelWorldRenderInput,
  formatSettledLandmarkFallbackSummary,
  projectPixelWorldRenderInput,
  settledLandmarkSummaryFromStage,
} from "./pixel_world_render_input.js";

describe("SettledLandmarkStamp projection and accessibility", () => {
  it("derives all four settled stamp bits and strictly honors the 200_000 ppm threshold and pocket visibility", () => {
    expect(CRITICAL_DURABILITY_WEAR_PPM).toBe(200_000);
    const activeSmelter = { factory_kind: "factory.smelter.mk1", power: { state: "active" }, durability_ppm: 199_999 };
    expect(deriveSettledLandmarkStampBits(activeSmelter)).toBe(
      SETTLED_LANDMARK_STAMP_BITS.active_smelter_hearth | SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear,
    );
    expect(deriveSettledLandmarkStampBits({ durability_ppm: 200_000 })).toBe(0);
    expect(deriveSettledLandmarkStampBits({ slag_subgrade_backfilled: true })).toBe(
      SETTLED_LANDMARK_STAMP_BITS.slag_subgrade_backfilled,
    );
    expect(deriveSettledLandmarkStampBits({ subsurface_pocket_revealed: true, pocket_visibility: "hidden" })).toBe(0);
    expect(deriveSettledLandmarkStampBits({ subsurface_pocket_revealed: true, pocket_visibility: "public" })).toBe(
      SETTLED_LANDMARK_STAMP_BITS.subsurface_pocket_revealed,
    );
    const hiddenLead = { id: "loc-hidden" };
    Object.defineProperty(hiddenLead, "unrevealed_pocket", { enumerable: true, get() { throw Error("hidden pocket read"); } });
    expect(deriveSettledLandmarkStampBits(hiddenLead)).toBe(0);
  });

  it("normalizes WorldView canonical decimal strings and rejects malformed numeric fields", () => {
    expect(deriveSettledLandmarkStampBits({ durability_ppm: "150000" })).toBe(
      SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear,
    );
    expect(deriveSettledLandmarkStampBits({ durability_ppm: "200000" })).toBe(0);
    expect(deriveSettledLandmarkStampBits({ settled_landmark_stamp_bits: "15" })).toBe(0x0f);
    expect(describeSettledLandmarkStamps("5", "en-US").map(s => s.key)).toEqual([
      "active_smelter_hearth",
      "critical_durability_wear",
    ]);
    for (const bad of ["", "  ", "150000px", "1e2", "NaN", true, false, null, undefined]) {
      expect(deriveSettledLandmarkStampBits({ durability_ppm: bad, settled_landmark_stamp_bits: bad })).toBe(0);
    }
  });

  it("emits non-color badge_shape, outline_glyph, and localized zh-CN / en-US accessible fallback summaries", () => {
    const allBits =
      SETTLED_LANDMARK_STAMP_BITS.active_smelter_hearth
      | SETTLED_LANDMARK_STAMP_BITS.slag_subgrade_backfilled
      | SETTLED_LANDMARK_STAMP_BITS.critical_durability_wear
      | SETTLED_LANDMARK_STAMP_BITS.subsurface_pocket_revealed;
    const zh = describeSettledLandmarkStamps(allBits, "zh-CN");
    const en = describeSettledLandmarkStamps(allBits, "en-US");
    expect(zh).toHaveLength(4);
    expect(new Set(zh.map(s => s.badge_shape)).size).toBe(4);
    expect(new Set(zh.map(s => s.outline_glyph)).size).toBe(4);
    const zhSummary = formatSettledLandmarkFallbackSummary([{ id: "site-a", stamp_bits: allBits }], "zh-CN");
    const enSummary = formatSettledLandmarkFallbackSummary([{ id: "site-a", stamp_bits: allBits }], "en-US");
    expect(zhSummary).toContain("定格地貌印记（静态）");
    expect(zhSummary).toContain("⌂[hearth_arch] 炉口已激活");
    expect(zhSummary).toContain("△[wear_chevron] 临界磨损(<20%)");
    expect(enSummary).toContain("Settled landmark stamps (static)");
    expect(enSummary).toContain("⬡[pocket_hex] Rich pocket revealed");
    expect(settledLandmarkSummaryFromStage(null, null, "en-US")).toBe("");
    expect(settledLandmarkSummaryFromStage({ settled_landmark_stamps: [] }, {}, "zh-CN")).toBe("");
    expect(
      settledLandmarkSummaryFromStage(null, { settled_landmark_stamps: [{ id: "smelter-9", stamp_bits: "1" }] }, "zh-CN"),
    ).toContain("smelter-9: ⌂[hearth_arch] 炉口已激活");
  });

  it("maintains legacy 500/100 and world_view 1000/200 parity within the 256 KiB legacy ceiling and stable caching", () => {
    const legacyInput = {
      locale: "zh-CN",
      snapshot: {
        time: 12,
        config: { space: { width_cm: 10000, depth_cm: 10000, height_cm: 1000 } },
        model: {
          module_visual_entities: {
            "smelter-1": {
              entity_id: "smelter-1",
              factory_kind: "factory.smelter.mk1",
              power: { state: "active" },
              durability_ppm: 150_000,
              anchor: { type: "absolute", data: { pos: { x_cm: 100, y_cm: 200, z_cm: 0 } } },
            },
          },
        },
      },
      lists: {
        agents: [],
        locations: [{ id: "site-1", pos: { x_cm: 300, y_cm: 400, z_cm: 0 }, slag_subgrade_backfilled: true, subsurface_pocket_revealed: true }],
      },
      gameplay: {},
    };
    const encodedA = encodePixelWorldRenderInput(legacyInput);
    const encodedB = encodePixelWorldRenderInput(legacyInput);
    expect(encodedA).toBe(encodedB);
    expect(new TextEncoder().encode(encodedA).byteLength).toBeLessThanOrEqual(256 * 1024);
    const dto = JSON.parse(encodedA);
    expect(dto.settled_landmark_stamps).toHaveLength(2);
    expect(dto.settled_landmark_stamps.every(s => s.reduced_motion_static === true)).toBe(true);

    const viewInput = {
      locale: "en-US",
      display_profile: "world_view_v1",
      worldView: {
        schema_version: 1,
        source_cut: "C1",
        entities: Array.from({ length: 1000 }, (_, i) => ({
          kind: "factory",
          entity_id: `F${String(i).padStart(4, "0")}`,
          render_record: {
            name: "F",
            pos: { x_cm: i, y_cm: 0, z_cm: 0 },
            active_smelter_hearth: i < 250,
          },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "C1" },
        })),
        aggregates: [],
        events: [],
        relations: [],
      },
    };
    const viewDto = projectPixelWorldRenderInput(viewInput);
    expect(viewDto.display_profile).toBe("world_view_v1");
    expect(viewDto.settled_landmark_stamps).toHaveLength(250);
    expect(viewDto.settled_landmark_stamps.filter(s => s.label.length > 0)).toHaveLength(200);
    expect(viewDto.settled_landmark_stamps[249].label).toBe("");
    expect(viewDto.settled_landmark_stamps[249].badge_shape).toBe("hearth_arch");
  });
});
