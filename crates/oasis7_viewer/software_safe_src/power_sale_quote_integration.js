import { createPowerSaleQuoteRequestModule } from "./power_sale_quote_request.js";
import { createPowerSaleQuoteStateModule } from "./power_sale_quote_state.js";

export function createPowerSaleQuoteIntegration(getDependencies) {
  let generation = 0;
  const generationTracker = { current: () => generation, bump: () => ++generation };
  const dependencies = { ...getDependencies(), generationTracker };
  return { ...createPowerSaleQuoteStateModule(dependencies), ...createPowerSaleQuoteRequestModule(dependencies) };
}
