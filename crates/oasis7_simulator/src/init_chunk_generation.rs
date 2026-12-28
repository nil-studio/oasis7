use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct ChunkGenerationSummary {
    pub coord: ChunkCoord,
    pub seed: u64,
    pub fragment_count: u32,
    pub block_count: u32,
    pub chunk_budget: ChunkResourceBudget,
}

fn empty_chunk_generation_summary(coord: ChunkCoord, seed: u64) -> ChunkGenerationSummary {
    ChunkGenerationSummary {
        coord,
        seed,
        fragment_count: 0,
        block_count: 0,
        chunk_budget: ChunkResourceBudget::default(),
    }
}

pub fn summarize_chunk_generation(
    model: &WorldModel,
    config: &WorldConfig,
    coord: ChunkCoord,
    seed: u64,
) -> ChunkGenerationSummary {
    let fragment_prefix = format!("frag-{}-{}-{}-", coord.x, coord.y, coord.z);
    let mut fragment_count = 0u32;
    let mut block_count = 0u32;

    for location in model.locations.values() {
        if !location.id.starts_with(&fragment_prefix) {
            continue;
        }
        if chunk_coord_of(location.pos, &config.space) != Some(coord) {
            continue;
        }
        fragment_count = fragment_count.saturating_add(1);
        if let Some(profile) = &location.fragment_profile {
            block_count = block_count.saturating_add(profile.blocks.blocks.len() as u32);
        }
    }

    let chunk_budget = model
        .chunk_resource_budgets
        .get(&coord)
        .cloned()
        .unwrap_or_default();

    ChunkGenerationSummary {
        coord,
        seed,
        fragment_count,
        block_count,
        chunk_budget,
    }
}

pub fn ensure_chunk_generated_at_positions(
    model: &mut WorldModel,
    config: &WorldConfig,
    init: &WorldInitConfig,
    positions: Vec<GeoPos>,
    asteroid_fragment_seed: Option<u64>,
) -> Result<(), WorldInitError> {
    let coords = positions
        .into_iter()
        .filter_map(|pos| chunk_coord_of(pos, &config.space))
        .collect::<Vec<_>>();
    ensure_chunk_generated_at_coords(model, config, init, coords, asteroid_fragment_seed)
}

pub fn ensure_chunk_generated_at_coords(
    model: &mut WorldModel,
    config: &WorldConfig,
    init: &WorldInitConfig,
    coords: Vec<ChunkCoord>,
    asteroid_fragment_seed: Option<u64>,
) -> Result<(), WorldInitError> {
    for coord in coords {
        if model
            .chunks
            .get(&coord)
            .is_some_and(|state| matches!(state, ChunkState::Generated | ChunkState::Exhausted))
        {
            continue;
        }
        generate_chunk_fragments(model, config, init, coord, asteroid_fragment_seed)?;
    }
    Ok(())
}

pub fn generate_chunk_fragments(
    model: &mut WorldModel,
    config: &WorldConfig,
    init: &WorldInitConfig,
    coord: crate::chunking::ChunkCoord,
    asteroid_fragment_seed: Option<u64>,
) -> Result<ChunkGenerationSummary, WorldInitError> {
    let base_seed = asteroid_fragment_seed
        .unwrap_or_else(|| init.seed.wrapping_add(init.asteroid_fragment.seed_offset));
    let seed = crate::chunking::chunk_seed(base_seed, coord);

    if !init.asteroid_fragment.enabled {
        model.chunks.insert(coord, ChunkState::Generated);
        model
            .chunk_resource_budgets
            .insert(coord, ChunkResourceBudget::default());
        return Ok(summarize_chunk_generation(model, config, coord, seed));
    }

    if !model.chunks.contains_key(&coord) {
        return Ok(empty_chunk_generation_summary(coord, seed));
    }
    if model
        .chunks
        .get(&coord)
        .is_some_and(|state| matches!(state, ChunkState::Generated | ChunkState::Exhausted))
    {
        return Ok(summarize_chunk_generation(model, config, coord, seed));
    }

    let Some(bounds) = crate::chunking::chunk_bounds(coord, &config.space) else {
        return Ok(empty_chunk_generation_summary(coord, seed));
    };

    let mut asteroid_fragment_config = config.asteroid_fragment.clone();
    if let Some(spacing) = init.asteroid_fragment.min_fragment_spacing_cm {
        asteroid_fragment_config.min_fragment_spacing_cm = spacing;
    }
    let spacing_cm = asteroid_fragment_config.min_fragment_spacing_cm.max(0);
    let max_fragments_per_chunk = asteroid_fragment_config.max_fragments_per_chunk.max(0) as usize;
    let max_blocks_per_fragment = asteroid_fragment_config.max_blocks_per_fragment.max(0) as usize;
    let max_blocks_per_chunk = asteroid_fragment_config.max_blocks_per_chunk.max(0) as usize;

    let local_space = chunk_local_space(bounds);
    if local_space.width_cm <= 0 || local_space.depth_cm <= 0 || local_space.height_cm <= 0 {
        model.chunks.insert(coord, ChunkState::Generated);
        model
            .chunk_resource_budgets
            .insert(coord, ChunkResourceBudget::default());
        return Ok(summarize_chunk_generation(model, config, coord, seed));
    }

    let incoming_boundary_reservations = model
        .chunk_boundary_reservations
        .remove(&coord)
        .unwrap_or_default();
    let neighbor_fragments = gather_neighbor_fragments(model, &config.space, coord);

    let fragments = generate_fragments(seed, &local_space, &asteroid_fragment_config);
    let mut chunk_budget = ChunkResourceBudget::default();
    let mut accepted_fragments = Vec::<AcceptedFragment>::new();
    let mut accepted_fragment_count = 0usize;
    let mut accepted_block_count = 0usize;

    for (idx, mut frag) in fragments.into_iter().enumerate() {
        if accepted_fragment_count >= max_fragments_per_chunk {
            break;
        }
        frag.id = format!("frag-{}-{}-{}-{}", coord.x, coord.y, coord.z, idx);
        frag.name = frag.id.clone();
        frag.pos.x_cm += bounds.min.x_cm;
        frag.pos.y_cm += bounds.min.y_cm;
        frag.pos.z_cm += bounds.min.z_cm;

        if model.locations.contains_key(&frag.id) {
            continue;
        }

        let fragment_radius_cm = frag.profile.radius_cm.max(0);
        if conflicts_with_neighbor_fragments(
            frag.pos,
            fragment_radius_cm,
            spacing_cm,
            &neighbor_fragments,
        ) {
            continue;
        }
        if conflicts_with_boundary_reservations(
            frag.pos,
            fragment_radius_cm,
            spacing_cm,
            &incoming_boundary_reservations,
        ) {
            continue;
        }

        let profile_seed = seed.wrapping_add((idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut fragment_profile = synthesize_fragment_profile(
            profile_seed,
            frag.profile.radius_cm,
            frag.profile.material,
        );

        let remaining_chunk_blocks = max_blocks_per_chunk.saturating_sub(accepted_block_count);
        if remaining_chunk_blocks == 0 {
            break;
        }
        let block_limit_for_fragment = max_blocks_per_fragment.min(remaining_chunk_blocks);
        if block_limit_for_fragment == 0 {
            break;
        }
        truncate_fragment_profile_blocks(&mut fragment_profile, block_limit_for_fragment);
        let kept_blocks = fragment_profile.blocks.blocks.len();
        if kept_blocks == 0 {
            continue;
        }

        let fragment_budget = synthesize_fragment_budget(&fragment_profile);
        chunk_budget.accumulate_fragment(&fragment_budget);
        frag.fragment_profile = Some(fragment_profile);
        frag.fragment_budget = Some(fragment_budget);

        accepted_fragment_count = accepted_fragment_count.saturating_add(1);
        accepted_block_count = accepted_block_count.saturating_add(kept_blocks);

        accepted_fragments.push(AcceptedFragment {
            fragment_id: frag.id.clone(),
            pos: frag.pos,
            radius_cm: fragment_radius_cm,
        });
        insert_location(model, frag)?;
    }

    model.chunks.insert(coord, ChunkState::Generated);
    model.chunk_resource_budgets.insert(coord, chunk_budget);

    for fragment in accepted_fragments {
        append_boundary_reservations_for_fragment(model, config, coord, fragment, spacing_cm);
    }

    Ok(summarize_chunk_generation(model, config, coord, seed))
}

#[derive(Debug, Clone)]
struct NeighborFragment {
    fragment_id: LocationId,
    source_chunk: ChunkCoord,
    pos: GeoPos,
    radius_cm: i64,
}

#[derive(Debug, Clone)]
struct AcceptedFragment {
    fragment_id: LocationId,
    pos: GeoPos,
    radius_cm: i64,
}

fn gather_neighbor_fragments(
    model: &WorldModel,
    space: &SpaceConfig,
    coord: ChunkCoord,
) -> Vec<NeighborFragment> {
    let neighbors = neighboring_chunk_coords(coord);
    model
        .locations
        .values()
        .filter(|location| location.id.starts_with("frag-"))
        .filter_map(|location| {
            let source_chunk = chunk_coord_of(location.pos, space)?;
            if !neighbors.contains(&source_chunk) {
                return None;
            }
            Some(NeighborFragment {
                fragment_id: location.id.clone(),
                source_chunk,
                pos: location.pos,
                radius_cm: location.profile.radius_cm.max(0),
            })
        })
        .collect()
}

fn neighboring_chunk_coords(coord: ChunkCoord) -> Vec<ChunkCoord> {
    let mut out = Vec::new();
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                out.push(ChunkCoord {
                    x: coord.x + dx,
                    y: coord.y + dy,
                    z: coord.z + dz,
                });
            }
        }
    }
    out
}

fn conflicts_with_neighbor_fragments(
    pos: GeoPos,
    radius_cm: i64,
    spacing_cm: i64,
    neighbors: &[NeighborFragment],
) -> bool {
    neighbors.iter().any(|neighbor| {
        let _tie_break_hint = (&neighbor.source_chunk, &neighbor.fragment_id);
        spacing_conflict(pos, radius_cm, neighbor.pos, neighbor.radius_cm, spacing_cm)
    })
}

fn conflicts_with_boundary_reservations(
    pos: GeoPos,
    radius_cm: i64,
    spacing_cm: i64,
    reservations: &[BoundaryReservation],
) -> bool {
    reservations.iter().any(|reservation| {
        let required_spacing = spacing_cm.max(reservation.min_spacing_cm.max(0));
        spacing_conflict(
            pos,
            radius_cm,
            reservation.source_pos,
            reservation.source_radius_cm.max(0),
            required_spacing,
        )
    })
}

fn spacing_conflict(
    a_pos: GeoPos,
    a_radius_cm: i64,
    b_pos: GeoPos,
    b_radius_cm: i64,
    spacing_cm: i64,
) -> bool {
    let dx = a_pos.x_cm - b_pos.x_cm;
    let dy = a_pos.y_cm - b_pos.y_cm;
    let dz = a_pos.z_cm - b_pos.z_cm;
    let min_dist = a_radius_cm.max(0) + b_radius_cm.max(0) + spacing_cm.max(0);
    (dx * dx + dy * dy + dz * dz) < (min_dist * min_dist)
}

fn append_boundary_reservations_for_fragment(
    model: &mut WorldModel,
    config: &WorldConfig,
    source_chunk: ChunkCoord,
    fragment: AcceptedFragment,
    spacing_cm: i64,
) {
    let influence_distance_cm = (fragment.radius_cm.max(0) + spacing_cm.max(0)) as f64;

    for neighbor in neighboring_chunk_coords(source_chunk) {
        let Some(state) = model.chunks.get(&neighbor) else {
            continue;
        };
        if !matches!(state, ChunkState::Unexplored) {
            continue;
        }
        let Some(neighbor_bounds) = crate::chunking::chunk_bounds(neighbor, &config.space) else {
            continue;
        };
        if point_to_chunk_distance_cm(fragment.pos, neighbor_bounds) > influence_distance_cm {
            continue;
        }

        let reservation = BoundaryReservation {
            source_chunk,
            source_fragment_id: fragment.fragment_id.clone(),
            source_pos: fragment.pos,
            source_radius_cm: fragment.radius_cm,
            min_spacing_cm: spacing_cm.max(0),
        };
        let entry = model
            .chunk_boundary_reservations
            .entry(neighbor)
            .or_default();
        entry.push(reservation);
        entry.sort_by(|left, right| {
            (left.source_chunk, left.source_fragment_id.as_str())
                .cmp(&(right.source_chunk, right.source_fragment_id.as_str()))
        });
    }
}

fn point_to_chunk_distance_cm(pos: GeoPos, bounds: crate::chunking::ChunkBounds) -> f64 {
    let dx = if pos.x_cm < bounds.min.x_cm {
        bounds.min.x_cm - pos.x_cm
    } else if pos.x_cm > bounds.max.x_cm {
        pos.x_cm - bounds.max.x_cm
    } else {
        0
    };
    let dy = if pos.y_cm < bounds.min.y_cm {
        bounds.min.y_cm - pos.y_cm
    } else if pos.y_cm > bounds.max.y_cm {
        pos.y_cm - bounds.max.y_cm
    } else {
        0
    };
    let dz = if pos.z_cm < bounds.min.z_cm {
        bounds.min.z_cm - pos.z_cm
    } else if pos.z_cm > bounds.max.z_cm {
        pos.z_cm - bounds.max.z_cm
    } else {
        0
    };
    ((dx * dx + dy * dy + dz * dz) as f64).sqrt()
}

fn chunk_local_space(bounds: crate::chunking::ChunkBounds) -> SpaceConfig {
    SpaceConfig {
        width_cm: bounds.max.x_cm - bounds.min.x_cm,
        depth_cm: bounds.max.y_cm - bounds.min.y_cm,
        height_cm: bounds.max.z_cm - bounds.min.z_cm,
    }
}

pub(super) fn initialize_chunk_index(model: &mut WorldModel, config: &WorldConfig) {
    for coord in chunk_coords(&config.space) {
        model.chunks.insert(coord, ChunkState::Unexplored);
    }
}

pub(super) fn gather_seed_positions(model: &WorldModel) -> Vec<GeoPos> {
    let mut positions: Vec<GeoPos> = model
        .locations
        .values()
        .map(|location| location.pos)
        .collect();
    positions.extend(model.agents.values().map(|agent| agent.pos));
    positions
}
