import { describe, expect, it } from "vitest";
import { createStore, $RAW } from "solid-js/store";
import { projectPixelWorldRenderInput, encodePixelWorldRenderInput } from "./pixel_world_render_input.js";
import { worldViewAuthorityKey } from "./pixel_world_world_view_delta.js";

describe("bounded renderer input", () => {
  it("preserves the public overview binding while excluding unrelated source evidence", () => {
    const worldView={world_id:'W',scope_id:'S',source_cut:'C',request_generation:'Q',completeness:'complete',source_frozen:true,entities:[],reorg_epoch:'2',
      source_binding:{version:{visibility_scope:'public',projection_revision:'v1',commit:{world:{world_id:'W',genesis_digest:'G'},binding:{provider_world_id:'P',branch_id:'main',reorg_generation:'2',authority_generation:'3',permission_generation:'4',governing_manifest_ref:'M'}}}}};
    Object.defineProperty(worldView.source_binding.version.commit,'reader_proof',{enumerable:true,get(){throw Error('private proof read');}});
    const projected=projectPixelWorldRenderInput({worldView}).worldView;
    expect(worldViewAuthorityKey(projected)).toBe(worldViewAuthorityKey(worldView));
    expect(projected.source_frozen).toBe(true);
    expect(projected.source_binding.version.commit.reader_proof).toBeUndefined();
  });
  it("keeps explicit factory type in display-only module fields without reading private data", () => {
    const module = {entity_id:"F",module_id:"runtime_factory",kind:"factory",factory_kind:"factory.smelter.mk1",label:"Fixture smelter",anchor:{type:"absolute",data:{pos:{x_cm:1,y_cm:2,z_cm:0}}}};
    Object.defineProperty(module,"private_stock",{enumerable:true,get(){throw Error("private field read");}});
    const source = {snapshot:{model:{module_visual_entities:{F:module}}}};
    expect(projectPixelWorldRenderInput(source).snapshot.model.module_visual_entities.F.factory_kind).toBe("factory.smelter.mk1");
    delete module.factory_kind;
    expect(projectPixelWorldRenderInput(source).snapshot.model.module_visual_entities.F.factory_kind).toBeUndefined();
  });

  it("does not traverse unrelated snapshot history or private agent data", () => {
    const agent = { id: "A", pos: { x_cm: 4, y_cm: 5, z_cm: 0 } };
    Object.defineProperty(agent, "cognition", { enumerable: true, get() { throw Error("private tree traversed"); } });
    const snapshot = { time: 9, config: { space: { width_cm: 100 } }, model: {} };
    Object.defineProperty(snapshot, "history", { enumerable: true, get() { throw Error("history traversed"); } });
    const dto = projectPixelWorldRenderInput({ snapshot, lists: { agents: [agent], locations: [] }, gameplay: {} });
    expect(dto.snapshot).toEqual({ time: 9, config: { space: { width_cm: 100 } }, model: {} });
    expect(dto.lists.agents).toEqual([{ id: "A", pos: { x_cm: 4, y_cm: 5, z_cm: 0 } }]);
  });
  it("crosses the boundary with detached ordinary objects and preserves source mutations", () => {
    const [input, setInput] = createStore({ snapshot: { time: 1, model: {} }, lists: { agents: [{ id: "001", pos: { x_cm: 2, y_cm: 3, z_cm: 0 } }] }, gameplay: {} });
    const dto = projectPixelWorldRenderInput(input);
    expect(dto.lists.agents[0][$RAW]).toBeUndefined();
    setInput("lists", "agents", 0, "pos", "x_cm", 12);
    expect(dto.lists.agents[0].pos.x_cm).toBe(2);
    expect(projectPixelWorldRenderInput(input).lists.agents[0].pos.x_cm).toBe(12);
    expect(JSON.parse(encodePixelWorldRenderInput(input)).schema_version).toBe(1);
  });
  it("rejects oversized displays explicitly instead of allocating unbounded input", () => {
    expect(() => projectPixelWorldRenderInput({ lists: { agents: Array.from({ length: 10001 }, (_, i) => ({ id: String(i) })) } })).toThrow(/capacity/);
    expect(() => encodePixelWorldRenderInput({ gameplay: { objective: "x".repeat(300000) } })).toThrow(/capacity/);
  });
  it("bounds module maps before reading values and avoids unused full lists with a world view", () => {
    const modules = Object.fromEntries(Array.from({length: 10001}, (_, i) => [String(i), null]));
    Object.defineProperty(modules, "0", {enumerable: true, get() { throw Error("unbounded value read"); }});
    expect(() => projectPixelWorldRenderInput({snapshot:{model:{module_visual_entities:modules}}})).toThrow(/capacity/);
    const lists = {};
    Object.defineProperty(lists, "agents", {get() { throw Error("unused source list read"); }});
    expect(projectPixelWorldRenderInput({lists, worldView:{entities:[]}}).lists).toEqual({agents:[],locations:[]});
  });
  it("clips ten thousand authorized actors stably while retaining semantic targets and location dependencies", () => {
    const agents = Array.from({length:9999}, (_, i) => ({id:`A${String(i).padStart(5,"0")}`,name:`Actor ${i}`,pos:{x_cm:i,y_cm:1,z_cm:0}}));
    agents[9998].location_id = "Z"; agents[9998].name = "😀".repeat(200);
    const source = {snapshot:{model:{},history:"x".repeat(5*1024*1024)},lists:{agents,locations:[{id:"Z",pos:{x_cm:99,y_cm:88,z_cm:0}}]},selectedKind:"agent",selectedId:"A09998",gameplay:{recommendedAction:{targetAgentId:"A09997"},receiptTargetAgentId:"A09996"}};
    const dto = projectPixelWorldRenderInput(source);
    expect(dto.lists.agents.length+dto.lists.locations.length).toBeLessThanOrEqual(500);
    for (const id of ["A09998","A09997","A09996"]) expect(dto.lists.agents.some(a=>a.id===id)).toBe(true);
    expect(dto.lists.locations[0].id).toBe("Z");
    expect(dto.display_budget.source_counts.agents).toBe(9999);
    expect(dto.display_budget.omitted_markers).toBe(9500);
    expect([...dto.lists.agents.find(a=>a.id==="A09998").name]).toHaveLength(128);
    expect(dto.snapshot.history).toBeUndefined();
    expect(source.lists.agents).toHaveLength(9999);
    source.lists.agents = [...agents].reverse();
    expect(projectPixelWorldRenderInput(source)).toEqual(dto);
  });
  it("reduces optional markers when rich resources exhaust the node budget", () => {
    const resources = Object.fromEntries(Array.from({length:30},(_,i)=>[`R${i}`,i]));
    const agents = Array.from({length:500},(_,i)=>({id:`A${i}`,resources,pos:{x_cm:i,y_cm:0,z_cm:0}}));
    const dto = projectPixelWorldRenderInput({lists:{agents,locations:[]},selectedKind:"agent",selectedId:"A499"});
    expect(dto.lists.agents.length).toBeLessThan(500);
    expect(dto.lists.agents.some(a=>a.id==="A499")).toBe(true);
    expect(dto.display_budget.omitted_markers).toBeGreaterThan(0);
  });
  it("fits authorized world-view factories in the bounded 1000 marker profile", () => {
    const entities = Array.from({length:1000},(_,i)=>({kind:"factory",entity_id:`F${String(i).padStart(4,"0")}`,render_record:{name:"Factory",pos:{x_cm:i,y_cm:0,z_cm:0}},provenance:{geometry_source:"authoritative",freshness:"current",valid_at_source_cut:"C"}}));
    const input = {worldView:{schema_version:1,source_cut:"C",entities,aggregates:[],events:[],relations:[]},navigation:{mode:"locate",target:{kind:"factory",id:"F0999"}}};
    const dto = projectPixelWorldRenderInput(input);
    expect(dto.worldView.entities).toHaveLength(1000);
    expect(dto.display_profile).toBe("world_view_v1");
    expect(dto.worldView.entities.some(e=>e.entity_id==="F0999")).toBe(true);
    expect(dto.display_budget.required_entities).toContain("factory:F0999");
    expect(dto.worldView.entities[0].provenance.freshness).toBe("current");
    input.worldView.entities = entities.filter(e=>e.entity_id!=="F0999");
    expect(projectPixelWorldRenderInput(input).worldView.entities.some(e=>e.entity_id==="F0999")).toBe(false);
    input.worldView.relations = Array(10001).fill({});
    expect(()=>projectPixelWorldRenderInput(input)).toThrow(/capacity/);
  });
  it("keeps visibility removals and authoritative intent envelopes in the projection", () => {
    const input = { snapshot: { player_gameplay: { primary_intent: { schema_version: 2, world_id: "W", status: "accepted" } }, model: { social_edges: {} } }, lists: { agents: [{ id: "A" }] }, gameplay: { blockerKind: "blocked", recentFeedback: { stage: "committed", agentId: "A" } } };
    expect(projectPixelWorldRenderInput(input).snapshot.player_gameplay.primary_intent.status).toBe("accepted");
    input.lists.agents = [];
    expect(projectPixelWorldRenderInput(input).lists.agents).toEqual([]);
    expect(projectPixelWorldRenderInput(input).gameplay.recentFeedback.stage).toBe("committed");
  });
  it("retains anchored crises (including hashed logistics_edge route IDs), site beacons, and real dilemma_inbox.cards actors ahead of 10k ambient entities while reserving label slots for selected overlays", () => {
    const agents = Array.from({length: 9850}, (_, i) => ({id: `A${String(i).padStart(5, "0")}`, name: `Ambient ${i}`, pos: {x_cm: i, y_cm: 1, z_cm: 0}}));
    const routeHash = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    const crises = Array.from({length: 60}, (_, i) => ({crisis_id: `C${String(i).padStart(3, "0")}`, kind: "solar_storm", severity: 3, phase: i < 20 ? "active" : "forecast", remaining_lead_ticks: i < 20 ? 0 : 4, current_tick_inflicts_loss: i < 20, anchor: i === 0 ? {anchor_kind: "logistics_edge", target: routeHash} : {anchor_kind: "chunk", target: {x: i % 4, y: 0, z: 0}}}));
    const beacons = Array.from({length: 80}, (_, i) => ({beacon_id: `B${String(i).padStart(3, "0")}`, site_id: "site-depot", location_id: "L-ANCHOR", side: "sell_material", material_kind: "hardware_part", remaining_qty: 5, unit_price_electricity_or_oc: 3, settlement_currency: "electricity", revision: 1, observer_colocated: true}));
    agents[9849].location_id = "L-ANCHOR";
    const source = {
      snapshot: {
        time: 42,
        config: {space: {width_cm: 10000000, depth_cm: 10000000, height_cm: 1000000}},
        player_gameplay: {dilemma_inbox: {window_completeness: "complete", cards: [{card_id: "card-1", agent_id: "A09848"}]}},
        model: {
          factory_site_authorities: {"site-depot": {location_id: "L-ANCHOR", active: true}},
          logistics_routes: {[routeHash]: {route_id: routeHash, from_ledger: "agent:A09847", to_ledger: "site:site-depot", available: true}},
        },
      },
      lists: {agents, locations: [{id: "L-ANCHOR", pos: {x_cm: 100, y_cm: 200, z_cm: 0}}]},
      selectedKind: "agent", selectedId: "A09849",
      gameplay: {visible_spatial_crises: crises, readable_site_beacons: beacons},
    };
    const encoded = encodePixelWorldRenderInput(source);
    expect(new TextEncoder().encode(encoded).byteLength).toBeLessThanOrEqual(256 * 1024);
    const dto = JSON.parse(encoded);
    expect(dto.lists.agents.length + dto.lists.locations.length + dto.gameplay.visible_spatial_crises.length + dto.gameplay.readable_site_beacons.length).toBeLessThanOrEqual(500);
    expect(dto.display_budget.required_entities).toContain("agent:A09848");
    expect(dto.lists.agents.some(a => a.id === "A09849") && dto.lists.agents.some(a => a.id === "A09848") && dto.lists.agents.some(a => a.id === "A09847") && dto.lists.locations.some(l => l.id === "L-ANCHOR")).toBe(true);
    expect(dto.gameplay.visible_spatial_crises).toHaveLength(60);
    expect(dto.gameplay.visible_spatial_crises[0].pos).toEqual({x_cm: 0.5 * (9847 + 100), y_cm: 0.5 * (1 + 200), z_cm: 0});
    expect(dto.gameplay.visible_spatial_crises[0].label).toBe("solar_storm");
    expect(dto.gameplay.readable_site_beacons).toHaveLength(80);
    expect(dto.gameplay.readable_site_beacons[0].label).toBe("hardware_part");
    expect(dto.gameplay.readable_site_beacons[79].label).toBe("");
    expect(dto.display_budget.projected_overlay_labels).toBe(100);
    const selectedBeaconDto = projectPixelWorldRenderInput({...source, selectedKind: "site_beacon", selectedId: "B079"});
    expect(selectedBeaconDto.gameplay.readable_site_beacons[79].label).toBe("hardware_part");
    expect(selectedBeaconDto.gameplay.readable_site_beacons[39].label).toBe("");
    expect(selectedBeaconDto.display_budget.projected_overlay_labels).toBe(100);
    const manyCrises = Array.from({length: 101}, (_, i) => ({crisis_id: `C${String(i).padStart(3, "0")}`, kind: "solar_storm", phase: "forecast", remaining_lead_ticks: 4, anchor: {anchor_kind: "chunk", target: {x: 0, y: 0, z: 0}}}));
    const selectedCrisisDto = projectPixelWorldRenderInput({lists: {agents: [], locations: []}, selectedKind: "spatial_crisis", selectedId: "C100", gameplay: {visible_spatial_crises: manyCrises}});
    expect(selectedCrisisDto.gameplay.visible_spatial_crises[100].label).toBe("solar_storm");
    expect(selectedCrisisDto.gameplay.visible_spatial_crises[99].label).toBe("");
    expect(selectedCrisisDto.display_budget.projected_overlay_labels).toBe(100);
    const fiveHundredAgents = agents.slice(0, 500);
    const inboxProtected = projectPixelWorldRenderInput({
      snapshot: {player_gameplay: {dilemma_inbox: {cards: [{card_id: "c-last", agent_id: "A00499"}]}}},
      lists: {agents: fiveHundredAgents, locations: []},
      gameplay: {visible_spatial_crises: [{crisis_id: "C-ONE", kind: "solar_storm", anchor: {anchor_kind: "chunk", target: {x: 0, y: 0, z: 0}}}]},
    });
    expect(inboxProtected.display_budget.required_entities).toEqual(["agent:A00499"]);
    expect(inboxProtected.lists.agents.some(a => a.id === "A00499")).toBe(true);
    const unanchored = Array.from({length: 500}, (_, i) => ({crisis_id: `U${i}`, kind: "solar_storm", anchor: {anchor_kind: "logistics_edge", target: "missing-route"}}));
    const keepAgents = projectPixelWorldRenderInput({lists: {agents: fiveHundredAgents, locations: []}, gameplay: {visible_spatial_crises: unanchored}});
    expect(keepAgents.lists.agents).toHaveLength(500);
    expect(keepAgents.gameplay.visible_spatial_crises).toHaveLength(0);
  });
  it("ignores world-view anchors whose provenance is not current so unrenderable beacons and route crises never displace valid actors", () => {
    const currentProv = {geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "C"};
    const currentAgents = Array.from({length: 999}, (_, i) => ({
      kind: "agent", entity_id: `A${String(i).padStart(4, "0")}`,
      render_record: {name: "Actor", pos: {x_cm: String(i), y_cm: "10", z_cm: "0"}},
      provenance: currentProv,
    }));
    const beacons = Array.from({length: 499}, (_, i) => ({
      beacon_id: `B${String(i).padStart(3, "0")}`, site_id: "site-depot", location_id: "L-STALE",
      material_kind: "hardware_part", remaining_qty: 2,
    }));
    const routeCrises = [{crisis_id: "C-ROUTE", kind: "route_jam", phase: "active", anchor: {anchor_kind: "logistics_edge", target: "R-STALE"}}];
    const relations = [{relation_id: "R-STALE", kind: "logistics_route", source_class: "runtime_projection", status: "active", freshness: "current", valid_at_source_cut: "C", from: {kind: "agent", id: "A0000"}, to: {kind: "location", id: "L-STALE"}}];
    for (const badProv of [
      {geometry_source: "authoritative", freshness: "unknown", valid_at_source_cut: "C"},
      {geometry_source: "authoritative", freshness: "last_known", valid_at_source_cut: "C"},
      {geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "OLD"},
      {geometry_source: "display_aggregation", freshness: "current", valid_at_source_cut: "C"},
    ]) {
      const beaconDto = projectPixelWorldRenderInput({
        worldView: {schema_version: 1, source_cut: "C", entities: [...currentAgents, {kind: "location", entity_id: "L-STALE", render_record: {pos: {x_cm: "50", y_cm: "60", z_cm: "0"}}, provenance: badProv}], relations: [], aggregates: [], events: []},
        gameplay: {readable_site_beacons: beacons},
      });
      expect(beaconDto.gameplay.readable_site_beacons).toHaveLength(0);
      expect(beaconDto.worldView.entities.filter(e => e.kind === "agent")).toHaveLength(999);
      const routeDto = projectPixelWorldRenderInput({
        worldView: {schema_version: 1, source_cut: "C", entities: [...currentAgents.slice(0, 998), {kind: "location", entity_id: "L-STALE", render_record: {pos: {x_cm: "50", y_cm: "60", z_cm: "0"}}, provenance: badProv}], relations, aggregates: [], events: []},
        gameplay: {visible_spatial_crises: routeCrises, readable_site_beacons: beacons},
      });
      expect(routeDto.gameplay.readable_site_beacons).toHaveLength(0);
      expect(routeDto.gameplay.visible_spatial_crises).toHaveLength(0);
      expect(routeDto.worldView.entities.filter(e => e.kind === "agent")).toHaveLength(998);
    }
    const staleDto = projectPixelWorldRenderInput({
      worldViewStale: true,
      worldView: {schema_version: 1, source_cut: "C", entities: [...currentAgents, {kind: "location", entity_id: "L-STALE", render_record: {pos: {x_cm: "50", y_cm: "60", z_cm: "0"}}, provenance: currentProv}], relations: [], aggregates: [], events: []},
      gameplay: {readable_site_beacons: beacons},
    });
    expect(staleDto.gameplay.readable_site_beacons).toHaveLength(0);
    expect(staleDto.worldView.entities.filter(e => e.kind === "agent")).toHaveLength(999);
  });
});
