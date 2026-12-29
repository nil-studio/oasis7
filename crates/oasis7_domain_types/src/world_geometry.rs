//! Shared chunk geometry values.
use crate::geometry::GeoPos;
use serde::{Deserialize, Serialize};

pub const CHUNK_SIZE_X_CM: i64 = 2_000_000;
pub const CHUNK_SIZE_Y_CM: i64 = 2_000_000;
pub const CHUNK_SIZE_Z_CM: i64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChunkCoord {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChunkBounds {
    pub min: GeoPos,
    pub max: GeoPos,
}

pub fn chunk_grid_dims(dimensions: (i64, i64, i64)) -> (i32, i32, i32) {
    // Reject unrepresentable axes (> i32::MAX chunks) fail-closed as 0 rather
    // than wrapping modulo 2^32 or aliasing out-of-range coordinates into i32::MAX - 1.
    let axis = |dim: i64, chunk: i64| i32::try_from(ceil_div_i64(dim.max(0), chunk)).unwrap_or(0);
    (
        axis(dimensions.0, CHUNK_SIZE_X_CM),
        axis(dimensions.1, CHUNK_SIZE_Y_CM),
        axis(dimensions.2, CHUNK_SIZE_Z_CM),
    )
}

pub fn chunk_coords(dimensions: (i64, i64, i64)) -> Vec<ChunkCoord> {
    let (gx, gy, gz) = chunk_grid_dims(dimensions);
    if gx <= 0 || gy <= 0 || gz <= 0 {
        return Vec::new();
    }
    let mut coords = Vec::new();
    for x in 0..gx {
        for y in 0..gy {
            for z in 0..gz {
                coords.push(ChunkCoord { x, y, z });
            }
        }
    }
    coords
}

pub fn chunk_coord_of(pos: GeoPos, dimensions: (i64, i64, i64)) -> Option<ChunkCoord> {
    if pos.x_cm < 0
        || pos.y_cm < 0
        || pos.z_cm < 0
        || pos.x_cm > dimensions.0
        || pos.y_cm > dimensions.1
        || pos.z_cm > dimensions.2
    {
        return None;
    }
    let (gx, gy, gz) = chunk_grid_dims(dimensions);
    if gx <= 0 || gy <= 0 || gz <= 0 {
        return None;
    }

    let to_idx = |coord_cm: i64, chunk: i64| i32::try_from(coord_cm / chunk).unwrap_or(i32::MAX);
    let x = clamp_chunk_index(to_idx(pos.x_cm, CHUNK_SIZE_X_CM), gx);
    let y = clamp_chunk_index(to_idx(pos.y_cm, CHUNK_SIZE_Y_CM), gy);
    let z = clamp_chunk_index(to_idx(pos.z_cm, CHUNK_SIZE_Z_CM), gz);
    Some(ChunkCoord { x, y, z })
}

pub fn chunk_bounds(coord: ChunkCoord, dimensions: (i64, i64, i64)) -> Option<ChunkBounds> {
    let (gx, gy, gz) = chunk_grid_dims(dimensions);
    if coord.x < 0 || coord.x >= gx || coord.y < 0 || coord.y >= gy || coord.z < 0 || coord.z >= gz
    {
        return None;
    }

    let min_x = coord.x as i64 * CHUNK_SIZE_X_CM;
    let min_y = coord.y as i64 * CHUNK_SIZE_Y_CM;
    let min_z = coord.z as i64 * CHUNK_SIZE_Z_CM;

    let max_x = ((coord.x as i64 + 1) * CHUNK_SIZE_X_CM).min(dimensions.0);
    let max_y = ((coord.y as i64 + 1) * CHUNK_SIZE_Y_CM).min(dimensions.1);
    let max_z = ((coord.z as i64 + 1) * CHUNK_SIZE_Z_CM).min(dimensions.2);

    Some(ChunkBounds {
        min: GeoPos::new(min_x, min_y, min_z),
        max: GeoPos::new(max_x, max_y, max_z),
    })
}

pub fn chunk_seed(world_seed: u64, coord: ChunkCoord) -> u64 {
    let mut x = world_seed ^ 0x9E37_79B9_7F4A_7C15;
    x ^= zigzag_i32(coord.x).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = splitmix64(x);
    x ^= zigzag_i32(coord.y).wrapping_mul(0x94D0_49BB_1331_11EB);
    x = splitmix64(x);
    x ^= zigzag_i32(coord.z).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    splitmix64(x)
}

fn ceil_div_i64(value: i64, divisor: i64) -> i64 {
    if value <= 0 || divisor <= 0 {
        return 0;
    }
    ((value - 1) / divisor) + 1
}

fn clamp_chunk_index(index: i32, grid: i32) -> i32 {
    if grid <= 0 {
        return 0;
    }
    if index < 0 {
        0
    } else if index >= grid {
        grid - 1
    } else {
        index
    }
}

fn zigzag_i32(value: i32) -> u64 {
    let v = value as i64;
    ((v << 1) ^ (v >> 63)) as u64
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

pub const SPACE_UNIT_CM: i64 = 1;
pub(crate) const DEFAULT_CLOUD_WIDTH_KM: i64 = 100;
pub(crate) const DEFAULT_CLOUD_DEPTH_KM: i64 = 100;
pub(crate) const DEFAULT_CLOUD_HEIGHT_KM: i64 = 10;
pub const DEFAULT_CLOUD_WIDTH_CM: i64 = DEFAULT_CLOUD_WIDTH_KM * 100_000;
pub const DEFAULT_CLOUD_DEPTH_CM: i64 = DEFAULT_CLOUD_DEPTH_KM * 100_000;
pub const DEFAULT_CLOUD_HEIGHT_CM: i64 = DEFAULT_CLOUD_HEIGHT_KM * 100_000;

pub(crate) fn space_distance_m(a: GeoPos, b: GeoPos) -> f64 {
    let dx_m = (a.x_cm as i128 - b.x_cm as i128) as f64 / 100.0;
    let dy_m = (a.y_cm as i128 - b.y_cm as i128) as f64 / 100.0;
    let dz_m = (a.z_cm as i128 - b.z_cm as i128) as f64 / 100.0;
    ((dx_m * dx_m) + (dy_m * dy_m) + (dz_m * dz_m)).sqrt()
}

pub fn space_distance_cm(a: GeoPos, b: GeoPos) -> i64 {
    const MAX_EXCLUSIVE_CM: f64 = -(i64::MIN as f64);
    let distance_cm = (space_distance_m(a, b) * 100.0).round();
    if !distance_cm.is_finite() || distance_cm >= MAX_EXCLUSIVE_CM {
        i64::MAX
    } else if distance_cm <= 0.0 {
        0
    } else {
        distance_cm as i64
    }
}

#[cfg(test)]
mod coordinate_tests {
    use super::*;

    #[test]
    fn geo_pos_new_keeps_integer_centimeter_coordinates() {
        let pos = GeoPos::new(10, -3, 4);

        assert_eq!(pos.x_cm, 10);
        assert_eq!(pos.y_cm, -3);
        assert_eq!(pos.z_cm, 4);
    }

    #[test]
    fn geo_pos_deserializes_legacy_float_centimeter_coordinates() {
        let decoded: GeoPos = serde_json::from_str(r#"{"x_cm":10.0,"y_cm":-3.0,"z_cm":4.0}"#)
            .expect("decode legacy float geopo");

        assert_eq!(decoded, GeoPos::new(10, -3, 4));
    }

    #[test]
    fn geo_pos_rejects_non_integral_float_coordinates() {
        let err = serde_json::from_str::<GeoPos>(r#"{"x_cm":10.5,"y_cm":-3.0,"z_cm":4.0}"#)
            .expect_err("non-integral coordinates should fail");

        assert!(err.to_string().contains("integer centimeter value"));
    }

    #[test]
    fn space_distance_cm_handles_extreme_coordinate_spans_without_overflow() {
        assert_eq!(
            space_distance_cm(GeoPos::new(300, 400, 0), GeoPos::new(0, 0, 0)),
            500
        );
        assert_eq!(
            space_distance_cm(GeoPos::new(i64::MAX, 0, 0), GeoPos::new(-1, 0, 0)),
            i64::MAX
        );
        assert_eq!(
            space_distance_cm(
                GeoPos::new(i64::MAX, i64::MAX, i64::MAX),
                GeoPos::new(i64::MIN, i64::MIN, i64::MIN),
            ),
            i64::MAX
        );
    }

    #[test]
    fn ceil_div_i64_handles_i64_max_without_overflow() {
        assert_eq!(ceil_div_i64(0, CHUNK_SIZE_X_CM), 0);
        assert_eq!(ceil_div_i64(-10, CHUNK_SIZE_X_CM), 0);
        assert_eq!(ceil_div_i64(10, 0), 0);
        assert_eq!(ceil_div_i64(1, CHUNK_SIZE_X_CM), 1);
        assert_eq!(ceil_div_i64(CHUNK_SIZE_X_CM, CHUNK_SIZE_X_CM), 1);
        assert_eq!(ceil_div_i64(CHUNK_SIZE_X_CM + 1, CHUNK_SIZE_X_CM), 2);
        assert_eq!(ceil_div_i64(i64::MAX, CHUNK_SIZE_X_CM), 4_611_686_018_428);
    }

    #[test]
    fn chunk_grid_dims_and_coord_of_reject_unrepresentable_grids_without_wrapping() {
        // Exactly i32::MAX chunks is representable, including its upper boundary edge.
        let max_repr_x = i64::from(i32::MAX) * CHUNK_SIZE_X_CM;
        let max_dims = (max_repr_x, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM);
        assert_eq!(chunk_grid_dims(max_dims), (i32::MAX, 1, 1));
        assert_eq!(
            chunk_coord_of(GeoPos::new(max_repr_x, 0, 0), max_dims),
            Some(ChunkCoord {
                x: i32::MAX - 1,
                y: 0,
                z: 0,
            })
        );

        // Axes requiring > i32::MAX chunks (including 2^32 + 5 which previously wrapped
        // to +5 under `as i32`) fail closed to 0 / None / empty without aliasing.
        for unrepr_chunks in [i64::from(i32::MAX) + 1, (1_i64 << 32) + 5] {
            let unrepr_x = unrepr_chunks * CHUNK_SIZE_X_CM;
            let dims = (unrepr_x, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM);
            assert_eq!(chunk_grid_dims(dims), (0, 1, 1));
            assert_eq!(chunk_coord_of(GeoPos::new(0, 0, 0), dims), None);
            assert_eq!(chunk_coord_of(GeoPos::new(unrepr_x - 1, 0, 0), dims), None);
            assert_eq!(chunk_bounds(ChunkCoord { x: 0, y: 0, z: 0 }, dims), None);
            assert!(chunk_coords(dims).is_empty());
        }
        assert_eq!(chunk_grid_dims((i64::MAX, i64::MAX, i64::MAX)), (0, 0, 0));
    }
}
