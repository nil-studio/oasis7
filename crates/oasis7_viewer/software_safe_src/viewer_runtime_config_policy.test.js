import { expect, it } from "vitest";
import { parseBrowserGameConfig, parseViewerRuntimeConfig } from "./viewer_runtime_config_policy.js";
const config = () => ({ endpoint: "/api/public/hosted-account/v2", servicePublicKey: "ab".repeat(32), participantIssuerPublicKey: "cd".repeat(32), world: { world_id: "world", genesis_digest: "genesis" }, identity: { service_id: "service", environment_id: "test", instance_epoch: "18446744073709551615" } });
it("disables absent browser trust and preserves exact u64 namespace", () => {
  expect(parseBrowserGameConfig()).toBeNull();
  const parsed = parseBrowserGameConfig(config());
  expect(parsed.identity.instance_epoch).toBe("18446744073709551615");
  expect(Object.isFrozen(parsed.world)).toBe(true);
});
it("rejects arbitrary gateways, missing pins and invalid namespace epochs", () => {
  for (const mutate of [c => c.endpoint = "https://evil.example", c => c.servicePublicKey = "", c => c.participantIssuerPublicKey = "", c => c.world.world_id = "", c => c.identity.instance_epoch = "18446744073709551616", c => c.identity.instance_epoch = "01", c => c.identity.instance_epoch = 1]) {
    const value = config(); mutate(value); expect(() => parseBrowserGameConfig(value)).toThrow();
  }
});
it("allows Continue only with explicit immutable hosted pins, never a custom endpoint", () => {
  const parse = (pins, deploymentMode = "hosted_public_join") => parseViewerRuntimeConfig({
    querySelectorAll: () => [{ type: "application/json", textContent: JSON.stringify({
      deploymentMode, viewerWsEndpoint: "wss://game.example/ws", orthogonalContinue: pins,
    }) }],
  }).orthogonalContinue;
  const { world, servicePublicKey } = config();
  const pins = { world, servicePublicKey };
  expect(parse(undefined)).toBeNull();
  const trusted = parse(pins);
  expect(trusted).toEqual(pins);
  expect(Object.isFrozen(trusted) && Object.isFrozen(trusted.world)).toBe(true);
  expect(() => parse(pins, "trusted_local_only")).toThrow();
  for (const bad of [null, {}, { world }, { ...pins, world: { ...world, genesis_digest: "" } },
    { ...pins, servicePublicKey: "A".repeat(64) }, { ...pins, endpoint: "https://other.example" },
    { ...pins, world: { ...world, actor: "another" } }]) expect(() => parse(bad)).toThrow();
});

it("distinguishes authenticated gameplay pins from explicit browser BYOK", () => {
  expect(() => parseViewerRuntimeConfig({
    querySelectorAll: () => [{ type: "application/json", textContent: JSON.stringify({
      deploymentMode: "trusted_local_only", viewerWsEndpoint: "ws://localhost", browserGameClient: config(),
    }) }],
  })).toThrow();
  expect(parseBrowserGameConfig(config()).byokEnabled).toBe(false);
  for (const byokEnabled of [false, true]) {
    expect(parseBrowserGameConfig({ ...config(), byokEnabled }).byokEnabled).toBe(byokEnabled);
  }
  for (const byokEnabled of [1, "true", null, {}]) {
    expect(() => parseBrowserGameConfig({ ...config(), byokEnabled })).toThrow();
  }
});

it("only accepts explicit trusted map selection with hosted game pins", () => {
  const parse = fields => parseViewerRuntimeConfig({ querySelectorAll: () => [{
    type: "application/json", textContent: JSON.stringify({ deploymentMode: "hosted_public_join",
      viewerWsEndpoint: "wss://play.example/ws?hostedMapEntry=true", browserGameClient: config(), ...fields }),
  }] });
  expect(parse({}).hostedMapEntry).toBeFalsy();
  expect(parse({ hostedMapEntry: false }).hostedMapEntry).toBeFalsy();
  expect(parse({ hostedMapEntry: true }).hostedMapEntry).toBe(true);
  expect(() => parse({ hostedMapEntry: true, browserGameClient: null })).toThrow();
  for (const value of [null, "true", 1, {}]) expect(() => parse({ hostedMapEntry: value })).toThrow();
});
