//! Client-side trust and scope checks for authenticated Game API reads.
use crate::{
    read_projection::WorldReadProjectionV1, remote_world_service::RemoteWorldServiceReader,
};

pub type GameReadClient = RemoteWorldServiceReader<WorldReadProjectionV1>;

pub(crate) fn validate_game_reader(client: &GameReadClient) -> Result<(), String> {
    let endpoint =
        url::Url::parse(&client.config().endpoint).map_err(|_| "invalid World Service endpoint")?;
    if endpoint.scheme() != "https"
        && !endpoint.host_str().is_some_and(|host| {
            host.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        })
    {
        return Err("Game API World Service requires HTTPS or a loopback IP endpoint".into());
    }
    let safe_id = |id: &str| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
    };
    if !safe_id(&client.config().expected_world.world_id)
        || !client
            .config()
            .scope_id
            .strip_prefix("agent:")
            .is_some_and(safe_id)
    {
        return Err(
            "Game API bootstrap requires URI-safe world/Agent identifiers and an agent scope"
                .into(),
        );
    }
    Ok(())
}
