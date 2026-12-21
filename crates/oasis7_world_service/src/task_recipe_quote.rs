//! Compatibility exports for the unique client quote contract.
pub use oasis7_client_api::world_service::task_recipe_quote::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SignedReadRequest;
    use crate::authority::sign_read_request;
    use crate::task_factory_quote::tests::{
        assert_common_quote_rejections, assert_quote_wire_rejections, quote_fixture_parts,
    };

    fn request() -> SignedReadRequest<TaskRecipeQuoteRequestV1> {
        let (key, context_proof, expected_base_binding) = quote_fixture_parts();
        sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof,
                expected_base_binding,
                factory_id: "factory".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                batches: 1,
            },
            &key,
        )
        .unwrap()
    }

    #[test]
    fn task_recipe_quote_requires_matching_strict_nested_signatures_and_history() {
        let original = request();
        assert!(verify_recipe_quote_request(&original).is_ok());
        assert_common_quote_rejections(
            TASK_RECIPE_QUOTE_PATH,
            &original,
            verify_recipe_quote_request,
            |r| &mut r.context_proof,
            |r| &mut r.expected_base_binding,
        );
    }

    #[test]
    fn task_recipe_quote_wire_rejects_caller_plan_authorization_and_duplicate_fields() {
        let original = request();
        assert_quote_wire_rejections(
            &original,
            &["plan", "authorization", "action"],
            "\"batches\":1",
            "\"batches\":1,\"batches\":2",
        );
    }
}
