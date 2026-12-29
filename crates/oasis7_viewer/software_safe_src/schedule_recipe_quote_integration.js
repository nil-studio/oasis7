import { createScheduleRecipeQuoteRequestModule } from "./schedule_recipe_quote_request.js";
import { createScheduleRecipeQuoteStateModule } from "./schedule_recipe_quote_state.js";

export function createScheduleRecipeQuoteIntegration(getDependencies) {
  let generation = 0;
  const generationTracker = { current: () => generation, bump: () => ++generation };
  const dependencies = { ...getDependencies(), generationTracker };
  return { ...createScheduleRecipeQuoteStateModule(dependencies), ...createScheduleRecipeQuoteRequestModule(dependencies) };
}
