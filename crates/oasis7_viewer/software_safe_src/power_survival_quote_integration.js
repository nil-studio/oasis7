import { createPowerSurvivalQuoteRequestModule } from "./power_survival_quote_request.js";
import { createPowerSurvivalQuoteStateModule } from "./power_survival_quote_state.js";

export function createPowerSurvivalQuoteIntegration(getDependencies) {
  let generation = 0;
  const generationTracker = { current: () => generation, bump: () => ++generation };
  const dependencies = { ...getDependencies(), generationTracker };
  return { ...createPowerSurvivalQuoteStateModule(dependencies), ...createPowerSurvivalQuoteRequestModule(dependencies) };
}
