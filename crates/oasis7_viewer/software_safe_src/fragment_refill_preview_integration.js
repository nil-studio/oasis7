import { createFragmentRefillPreviewRequestModule } from "./fragment_refill_preview_request.js";
import { createFragmentRefillPreviewStateModule } from "./fragment_refill_preview_state.js";

export function createFragmentRefillPreviewIntegration(getDependencies) {
  let generation = 0;
  const generationTracker = { current: () => generation, bump: () => ++generation };
  const dependencies = { ...getDependencies(), generationTracker };
  return { ...createFragmentRefillPreviewStateModule(dependencies), ...createFragmentRefillPreviewRequestModule(dependencies) };
}
