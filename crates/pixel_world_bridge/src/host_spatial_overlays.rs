use super::{arr, obj, str_key};
use serde_json::{Map, Value, json};

const CHUNK_XY_CM: f64 = 2_000_000.0;
const CHUNK_Z_CM: f64 = 1_000_000.0;

fn coordinate(value: &Value) -> Option<f64> {
    let n = value.as_f64().or_else(|| value.as_str()?.parse().ok())?;
    (n.is_finite() && n.abs() <= 9_007_199_254_740_991.0).then_some(n)
}
fn bounds(world: &Value) -> Option<(f64, f64)> {
    let (w, d) = (
        coordinate(&world["width_cm"])?,
        coordinate(&world["depth_cm"])?,
    );
    (w > 0.0 && d > 0.0).then_some((w, d))
}
fn point(value: &Value, world: &Value) -> Option<Value> {
    let (x, y, z) = (
        coordinate(&value["x_cm"])?,
        coordinate(&value["y_cm"])?,
        coordinate(&value["z_cm"])?,
    );
    let (width, depth) = bounds(world)?;
    (x >= 0.0 && y >= 0.0 && x <= width && y <= depth).then(|| json!({"x_cm":x,"y_cm":y,"z_cm":z}))
}
fn gp_point(value: &Value, world: &Value) -> Option<Value> {
    let (x, y) = (coordinate(&value["x_cm"])?, coordinate(&value["y_cm"])?);
    let z = coordinate(&value["z_cm"]).unwrap_or(0.0);
    if x < 0.0 || y < 0.0 || bounds(world).is_some_and(|(w, d)| x > w || y > d) {
        return None;
    }
    Some(json!({"x_cm":x,"y_cm":y,"z_cm":z}))
}
fn chunk_point(value: &Value, world: &Value) -> Option<Value> {
    let (cx, cy) = (value["x"].as_i64()?, value["y"].as_i64()?);
    let cz = value["z"].as_i64().unwrap_or(0);
    if cx < 0 || cy < 0 || cz < 0 {
        return None;
    }
    let (x0, y0, z) = (
        cx as f64 * CHUNK_XY_CM,
        cy as f64 * CHUNK_XY_CM,
        cz as f64 * CHUNK_Z_CM,
    );
    if let Some((w, d)) = bounds(world) {
        if x0 > w || y0 > d {
            return None;
        }
        let (x1, y1) = (
            ((cx + 1) as f64 * CHUNK_XY_CM).min(w),
            ((cy + 1) as f64 * CHUNK_XY_CM).min(d),
        );
        return Some(json!({"x_cm":0.5*(x0+x1),"y_cm":0.5*(y0+y1),"z_cm":z}));
    }
    Some(json!({"x_cm":x0+0.5*CHUNK_XY_CM,"y_cm":y0+0.5*CHUNK_XY_CM,"z_cm":z}))
}
fn nonempty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    str_key(value, key).filter(|s| !s.trim().is_empty())
}
fn decimal(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u64>().is_ok()
    })
}

pub(super) fn project(input: &Value, world: &Value) -> (Vec<Value>, Vec<Value>) {
    let view = obj(input, "worldView");
    let Some(cut) = nonempty(view, "source_cut") else {
        return (vec![], vec![]);
    };
    let stale = input["worldViewStale"].as_bool().unwrap_or(false);
    let aggregates=arr(view,"aggregates").iter().filter_map(|a|{
        let provenance=obj(a,"provenance");
        if stale || str_key(provenance,"geometry_source")!=Some("display_aggregation") || str_key(provenance,"freshness")!=Some("current") || str_key(provenance,"valid_at_source_cut")!=Some(cut) {return None;}
        let pos=point(obj(a,"position"),world)?;
        let b=obj(a,"bounds");
        let x0=coordinate(&b["min_x_cm"])?; let x1=coordinate(&b["max_x_cm"])?;
        let y0=coordinate(&b["min_y_cm"])?; let y1=coordinate(&b["max_y_cm"])?;
        let x=pos["x_cm"].as_f64()?;let y=pos["y_cm"].as_f64()?;
        if x0>x1 || y0>y1 || x<x0 || x>x1 || y<y0 || y>y1 {return None;}
        let count=decimal(&a["member_count"])?;
        Some(json!({"id":nonempty(a,"aggregate_id")?,"label":nonempty(a,"label").unwrap_or(""),"member_count":count,"pos":pos,"historical":false}))
    }).collect();
    let events:Vec<Value>=arr(view,"events").iter().filter_map(|event|{
        let identity=obj(event,"identity");
        let epoch=decimal(&identity["reorg_epoch"])?; let sequence=decimal(&identity["event_seq"])?;
        if nonempty(identity,"world_id")!=nonempty(view,"world_id") || nonempty(identity,"world_id").is_none()
            || Some(epoch)!=decimal(&view["reorg_epoch"]) || event.get("feed_ref")!=Some(identity)
            || str_key(event,"source_class")!=Some("runtime_journal_payload") || str_key(event,"source_cut")!=Some(cut) {return None;}
        let world_id=nonempty(identity,"world_id")?;
        let canonical_id=format!("{world_id}:{epoch}:{sequence}");
        if str_key(event,"event_id")!=Some(canonical_id.as_str()) {return None;}
        let freshness=str_key(event,"freshness")?;
        if !matches!(freshness,"current"|"last_known") {return None;}
        Some(json!({"id":nonempty(event,"event_id")?,"label":nonempty(event,"label").unwrap_or(""),"pos":point(obj(event,"position"),world)?,"historical":stale || freshness=="last_known","member_count":Value::Null}))
    }).collect();
    let mut unique = std::collections::BTreeMap::<String, Option<Value>>::new();
    for event in events {
        let id = event["id"]
            .as_str()
            .expect("validated event identity")
            .to_owned();
        match unique.entry(id) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Some(event));
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                if slot.get().as_ref() != Some(&event) {
                    slot.insert(None);
                }
            }
        }
    }
    (aggregates, unique.into_values().flatten().collect())
}

pub(super) fn project_gameplay(
    input: &Value,
    world: &Value,
    locations: &Map<String, Value>,
    links: &[Value],
) -> (Vec<Value>, Vec<Value>) {
    let (gp, pg) = (
        obj(input, "gameplay"),
        obj(obj(input, "snapshot"), "player_gameplay"),
    );
    fn pick<'a>(a: &'a Value, b: &'a Value, s: &str, c: &str) -> &'a [Value] {
        a.get(s)
            .or_else(|| a.get(c))
            .or_else(|| b.get(s))
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }
    let facs = pick(gp, pg, "micro_depot_facilities", "microDepotFacilities");
    let loc_pt = |id: Option<&str>| {
        locations
            .get(id?)
            .and_then(|l| gp_point(obj(l, "pos"), world))
    };
    let fac_loc = |sid: Option<&str>| {
        let sid = sid?;
        facs.iter().find_map(|f| {
            let fid = nonempty(f, "facility_id").or_else(|| nonempty(f, "facilityId"))?;
            (fid == sid)
                .then(|| nonempty(f, "location_id").or_else(|| nonempty(f, "locationId")))?
        })
    };
    let midpoint = |pa: &Value, pb: &Value| {
        Some(json!({
            "x_cm": 0.5 * (pa["x_cm"].as_f64()? + pb["x_cm"].as_f64()?),
            "y_cm": 0.5 * (pa["y_cm"].as_f64()? + pb["y_cm"].as_f64()?),
            "z_cm": 0.5 * (pa["z_cm"].as_f64()? + pb["z_cm"].as_f64()?),
        }))
    };
    let resolve_pos = |v: &Value, is_beacon: bool| {
        let anc = obj(v, "anchor");
        gp_point(obj(v, "pos"), world)
            .or_else(|| gp_point(obj(v, "position"), world))
            .or_else(|| chunk_point(obj(v, "chunk_coord"), world))
            .or_else(|| {
                (str_key(anc, "anchor_kind") == Some("chunk"))
                    .then(|| chunk_point(obj(anc, "target"), world))
                    .flatten()
            })
            .or_else(|| {
                (str_key(anc, "type") == Some("absolute"))
                    .then(|| gp_point(obj(obj(anc, "data"), "pos"), world))
                    .flatten()
            })
            .or_else(|| {
                loc_pt(
                    nonempty(v, "location_id")
                        .or_else(|| nonempty(obj(anc, "data"), "location_id"))
                        .or_else(|| is_beacon.then(|| fac_loc(nonempty(v, "site_id"))).flatten()),
                )
            })
            .or_else(|| {
                let target = (str_key(anc, "anchor_kind") == Some("logistics_edge"))
                    .then(|| nonempty(anc, "target"))
                    .flatten()?;
                if let Some(link) = links.iter().find(|l| {
                    str_key(l, "id").is_some_and(|id| {
                        id == target
                            || id.strip_prefix("logistics_route:") == Some(target)
                            || id.strip_prefix("route:") == Some(target)
                    })
                }) {
                    let (pa, pb) = (
                        gp_point(obj(link, "from"), world)?,
                        gp_point(obj(link, "to"), world)?,
                    );
                    return midpoint(&pa, &pb);
                }
                let (a, b) = target.split_once("->")?;
                midpoint(&loc_pt(Some(a))?, &loc_pt(Some(b))?)
            })
    };
    let cap = if str_key(input, "display_profile") == Some("world_view_v1") {
        200
    } else {
        100
    };
    let is_priority = |kind: &str, id: &str| {
        (str_key(input, "selectedKind") == Some(kind) && str_key(input, "selectedId") == Some(id))
            || {
                let nav = obj(obj(input, "navigation"), "target");
                str_key(nav, "kind") == Some(kind) && str_key(nav, "id") == Some(id)
            }
    };
    let mut labels = 0usize;
    let mut take_label = |v: &Value, fallback: Option<&str>| -> String {
        if let Some(raw_l) = v.get("label").and_then(Value::as_str) {
            if raw_l.trim().is_empty() || labels >= cap {
                return String::new();
            }
            labels += 1;
            return raw_l.chars().take(128).collect();
        }
        if let Some(f) = fallback
            && labels < cap
        {
            labels += 1;
            return f.chars().take(128).collect();
        }
        String::new()
    };
    let crisis_entries: Vec<(&str, Value, &str, &Value)> =
        pick(gp, pg, "visible_spatial_crises", "visibleSpatialCrises")
            .iter()
            .filter_map(|c| {
                let phase = nonempty(c, "phase")
                    .or_else(|| nonempty(c, "status"))
                    .unwrap_or("active");
                if matches!(phase, "resolved" | "expired") {
                    return None;
                }
                Some((
                    nonempty(c, "crisis_id").or_else(|| nonempty(c, "id"))?,
                    resolve_pos(c, false)?,
                    phase,
                    c,
                ))
            })
            .collect();
    let beacon_entries: Vec<(&str, Value, bool, &Value)> =
        pick(gp, pg, "readable_site_beacons", "readableSiteBeacons")
            .iter()
            .filter_map(|b| {
                if matches!(
                    nonempty(b, "status"),
                    Some("resolved" | "expired" | "cancelled" | "closed")
                ) {
                    return None;
                }
                let colocated = b["observer_colocated"]
                    .as_bool()
                    .or_else(|| b["co_located_fulfillable"].as_bool())
                    .unwrap_or(true);
                Some((
                    nonempty(b, "beacon_id").or_else(|| nonempty(b, "id"))?,
                    resolve_pos(b, true)?,
                    colocated,
                    b,
                ))
            })
            .collect();
    let mut crisis_labels = vec![String::new(); crisis_entries.len()];
    let mut beacon_labels = vec![String::new(); beacon_entries.len()];
    for (idx, (id, _, _, c)) in crisis_entries.iter().enumerate() {
        if is_priority("spatial_crisis", id) {
            crisis_labels[idx] = take_label(c, nonempty(c, "kind"));
        }
    }
    for (idx, (id, _, _, b)) in beacon_entries.iter().enumerate() {
        if is_priority("site_beacon", id) {
            beacon_labels[idx] = take_label(b, nonempty(b, "material_kind"));
        }
    }
    for (idx, (id, _, _, c)) in crisis_entries.iter().enumerate() {
        if !is_priority("spatial_crisis", id) {
            crisis_labels[idx] = take_label(c, nonempty(c, "kind"));
        }
    }
    for (idx, (id, _, _, b)) in beacon_entries.iter().enumerate() {
        if !is_priority("site_beacon", id) {
            beacon_labels[idx] = take_label(b, nonempty(b, "material_kind"));
        }
    }
    let crises = crisis_entries
        .into_iter()
        .zip(crisis_labels)
        .map(|((id, pos, phase, c), label)| {
            let lead = (!label.is_empty() && phase != "active")
                .then(|| {
                    c["remaining_lead_ticks"]
                        .as_u64()
                        .filter(|&n| n > 0)
                        .map(|n| format!("T-{n}"))
                })
                .flatten();
            json!({"id":id,"label":label,"pos":pos,"historical":phase!="active","member_count":lead})
        })
        .collect();
    let beacons = beacon_entries
        .into_iter()
        .zip(beacon_labels)
        .map(|((id, pos, colocated, b), label)| {
            let qty = (!label.is_empty() && !label.contains('×'))
                .then(|| {
                    b["remaining_qty"]
                        .as_i64()
                        .filter(|&q| q > 0)
                        .map(|q| format!("×{q}"))
                })
                .flatten();
            json!({"id":id,"label":label,"pos":pos,"historical":!colocated,"member_count":qty})
        })
        .collect();
    (crises, beacons)
}

#[cfg(test)]
#[path = "host_spatial_overlay_tests.rs"]
mod tests;
