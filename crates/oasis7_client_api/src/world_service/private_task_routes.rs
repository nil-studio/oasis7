//! Stable route and rejection identifiers shared by transports and quote clients.
//! The business payloads live in oasis7_client_gateway.
pub const TASK_RECIPE_QUOTE_PATH: &str = "/v1/world/private-task/recipe-quote";
pub const TASK_FACTORY_QUOTE_PATH: &str = "/v1/world/private-task/factory-quote";

/// Fixed public categories for read-only snapshot races, never authority conflicts.
pub const TASK_QUOTE_BASE_DRIFT: &str = "task_quote_base_drift";
pub const TASK_QUOTE_DELIVERY_DRIFT: &str = "task_quote_delivery_drift";
