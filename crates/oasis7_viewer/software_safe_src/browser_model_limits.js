// Shared per-run execution/resource ceilings. Individual BYOK account policy stays in its own store.
export const BROWSER_GAME_RUN_LIMITS = Object.freeze({ maxCalls: 8, maxTokens: 131072,
  maxOutputTokens: 512, maxDeviceOutputBytes: 8192, maxDeviceBytes: 131072, maxDurationMs: 120000 });
