// Action's adjacent-tag Serialize contract, delegated to the AST-generated serializer.
use super::Action;
use serde::Serialize;
use serde::ser::Serializer;

impl Serialize for Action {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        super::generated_action_serialize::serialize_action_generated(self, serializer)
    }
}
