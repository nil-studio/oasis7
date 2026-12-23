use super::*;

pub(crate) const STAMP_ACTIVE_SMELTER_HEARTH: u8 = 1 << 0;
pub(crate) const STAMP_SLAG_SUBGRADE_BACKFILLED: u8 = 1 << 1;
pub(crate) const STAMP_CRITICAL_DURABILITY_WEAR: u8 = 1 << 2;
pub(crate) const STAMP_SUBSURFACE_POCKET_REVEALED: u8 = 1 << 3;

const KNOWN_STAMP_MASK: u8 = 0x0f;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct SettledLandmarkStampVisual {
    pub id: String,
    pub pos: Position,
    #[serde(default)]
    pub stamp_bits: u8,
    #[serde(default)]
    pub badge_shape: String,
    #[serde(default)]
    pub outline_glyph: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub reduced_motion_static: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StampGlyphSpec {
    pub bit: u8,
    pub badge_shape: &'static str,
    pub outline_glyph: &'static str,
    pub width: f32,
    pub height: f32,
    pub rotation_rad: f32,
    pub color: [u8; 3],
}

pub(crate) fn glyph_specs_for_bits(stamp_bits: u8) -> Vec<StampGlyphSpec> {
    let bits = stamp_bits & KNOWN_STAMP_MASK;
    let mut specs = Vec::new();
    if bits & STAMP_ACTIVE_SMELTER_HEARTH != 0 {
        specs.push(StampGlyphSpec {
            bit: STAMP_ACTIVE_SMELTER_HEARTH,
            badge_shape: "hearth_arch",
            outline_glyph: "⌂",
            width: 10.0,
            height: 10.0,
            rotation_rad: std::f32::consts::FRAC_PI_4,
            color: [245, 158, 11],
        });
    }
    if bits & STAMP_SLAG_SUBGRADE_BACKFILLED != 0 {
        specs.push(StampGlyphSpec {
            bit: STAMP_SLAG_SUBGRADE_BACKFILLED,
            badge_shape: "subgrade_grid",
            outline_glyph: "▦",
            width: 14.0,
            height: 4.0,
            rotation_rad: 0.0,
            color: [148, 163, 184],
        });
    }
    if bits & STAMP_CRITICAL_DURABILITY_WEAR != 0 {
        specs.push(StampGlyphSpec {
            bit: STAMP_CRITICAL_DURABILITY_WEAR,
            badge_shape: "wear_chevron",
            outline_glyph: "△",
            width: 8.0,
            height: 8.0,
            rotation_rad: std::f32::consts::FRAC_PI_3,
            color: [239, 68, 68],
        });
    }
    if bits & STAMP_SUBSURFACE_POCKET_REVEALED != 0 {
        specs.push(StampGlyphSpec {
            bit: STAMP_SUBSURFACE_POCKET_REVEALED,
            badge_shape: "pocket_hex",
            outline_glyph: "⬡",
            width: 11.0,
            height: 7.0,
            rotation_rad: std::f32::consts::FRAC_PI_6,
            color: [56, 189, 248],
        });
    }
    specs
}

pub(super) fn hash(hasher: &mut DefaultHasher, state: &RenderState, text: bool) {
    state.settled_landmark_stamps.len().hash(hasher);
    for stamp in &state.settled_landmark_stamps {
        stamp.id.hash(hasher);
        hash_position(hasher, &stamp.pos);
        stamp.stamp_bits.hash(hasher);
        stamp.reduced_motion_static.hash(hasher);
        if text {
            stamp.badge_shape.hash(hasher);
            stamp.outline_glyph.hash(hasher);
            stamp.label.hash(hasher);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_defaults_keep_legacy_payloads_compatible() {
        let legacy = serde_json::json!({
            "id": "smelter-1",
            "pos": {"x_cm": 100.0, "y_cm": 200.0, "z_cm": 0.0}
        });
        let visual: SettledLandmarkStampVisual = serde_json::from_value(legacy).unwrap();
        assert_eq!(visual.stamp_bits, 0);
        assert!(visual.reduced_motion_static);
        assert!(visual.badge_shape.is_empty());
        assert!(glyph_specs_for_bits(visual.stamp_bits).is_empty());
    }

    #[test]
    fn all_four_stamp_bits_map_to_distinct_geometric_specs() {
        let all_bits = STAMP_ACTIVE_SMELTER_HEARTH
            | STAMP_SLAG_SUBGRADE_BACKFILLED
            | STAMP_CRITICAL_DURABILITY_WEAR
            | STAMP_SUBSURFACE_POCKET_REVEALED;
        let specs = glyph_specs_for_bits(all_bits | 0xf0);
        assert_eq!(specs.len(), 4);
        assert_eq!(specs[0].badge_shape, "hearth_arch");
        assert_eq!(specs[1].badge_shape, "subgrade_grid");
        assert_eq!(specs[2].badge_shape, "wear_chevron");
        assert_eq!(specs[3].badge_shape, "pocket_hex");
        let unique_glyphs: std::collections::HashSet<_> =
            specs.iter().map(|s| s.outline_glyph).collect();
        assert_eq!(unique_glyphs.len(), 4);
    }
}
