import { createTransferMaterialQuoteRequestModule } from "./transfer_material_quote_request.js";
import { createTransferMaterialQuoteStateModule } from "./transfer_material_quote_state.js";

export function createTransferMaterialQuoteIntegration(getDependencies) {
  let generation = 0;
  const generationTracker = { current: () => generation, bump: () => ++generation };
  const dependencies = { ...getDependencies(), generationTracker };
  return { ...createTransferMaterialQuoteStateModule(dependencies), ...createTransferMaterialQuoteRequestModule(dependencies) };
}
