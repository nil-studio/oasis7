//! Client-side trust and scope checks for authenticated Game API reads.
pub use crate::remote_world_service::GameReadClient;

pub fn validate_game_reader(client: &GameReadClient) -> Result<(), String> {
    client.config().validate_game_read_bootstrap()
}
