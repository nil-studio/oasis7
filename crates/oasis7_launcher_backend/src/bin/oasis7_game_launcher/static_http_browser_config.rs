//! Browser BYOK and orthogonal Continue deployment gates and public trust pins for the Viewer.
//! The issuer seed stays zeroized here; only its public key reaches the config.

pub(super) fn configure_browser_game(config: String) -> Result<String, String> {
    let config = configure_continue(config, |key| std::env::var(key))?;
    match std::env::var("OASIS7_BROWSER_BYOK_ENABLED").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => Ok(config),
        Ok("1") => {
            for flag in [
                "OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED",
                "OASIS7_HOSTED_OWNER_CONTROL_ENABLED",
                "OASIS7_HOSTED_EXECUTOR_CONTROL_ENABLED",
            ] {
                if std::env::var(flag).as_deref() != Ok("1") {
                    return Err(format!("browser BYOK requires {flag}=1"));
                }
            }
            let trust = std::env::var("OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST")
                .map_err(|_| "browser BYOK requires participant trust")?;
            let config = super::super::viewer_runtime_config::enable_browser_game(&config, &trust)?;
            let mut value: serde_json::Value =
                serde_json::from_str(&config).map_err(|_| "invalid viewer config")?;
            let required =
                |name| std::env::var(name).map_err(|_| format!("browser BYOK requires {name}"));
            let epoch = required("OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH")?
                .parse::<u64>()
                .map_err(|_| "invalid browser identity epoch")?;
            if epoch == 0 {
                return Err("invalid browser identity epoch".into());
            }
            let issuer =
                zeroize::Zeroizing::new(required("OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY")?);
            let seed = zeroize::Zeroizing::new(
                hex::decode(issuer.as_str()).map_err(|_| "invalid browser issuer")?,
            );
            let seed: &[u8; 32] = seed
                .as_slice()
                .try_into()
                .map_err(|_| "invalid browser issuer")?;
            value["browserGameClient"]["participantIssuerPublicKey"] =
                serde_json::json!(hex::encode(
                    ed25519_dalek::SigningKey::from_bytes(seed)
                        .verifying_key()
                        .to_bytes()
                ));
            value["browserGameClient"]["identity"] = serde_json::json!({"service_id":required("OASIS7_HOSTED_IDENTITY_SERVICE_ID")?,"environment_id":required("OASIS7_HOSTED_IDENTITY_ENVIRONMENT")?,"instance_epoch":epoch.to_string()});
            serde_json::to_string(&value).map_err(|_| "invalid viewer config".into())
        }
        _ => Err("OASIS7_BROWSER_BYOK_ENABLED must be 0 or 1".into()),
    }
}

/// Pin the same world and signing service as participant entry. The browser
/// contacts its own origin only, never the private participant upstream.
fn configure_continue(
    config: String,
    get: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<String, String> {
    match get("OASIS7_BROWSER_ORTHOGONAL_CONTINUE_ENABLED").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => return Ok(config),
        Ok("1") => {}
        _ => return Err("OASIS7_BROWSER_ORTHOGONAL_CONTINUE_ENABLED must be 0 or 1".into()),
    }
    let mut value: serde_json::Value =
        serde_json::from_str(&config).map_err(|_| "invalid viewer config")?;
    if value["deploymentMode"] != "hosted_public_join"
        || get("OASIS7_HOSTED_IDENTITY_V2_ENABLED").as_deref() != Ok("1")
    {
        return Err("browser Continue requires hosted Identity v2".into());
    }
    let trust = get("OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST")
        .map_err(|_| "browser Continue requires participant trust")?;
    let pinned = super::super::viewer_runtime_config::browser_game_trust(&trust)?;
    let world = get("OASIS7_HOSTED_WORLD_ID").map_err(|_| "browser Continue requires world ID")?;
    if pinned["world"]["world_id"] != world {
        return Err("browser Continue world mismatch".into());
    }
    value["orthogonalContinue"] = serde_json::json!({
        "servicePublicKey": pinned["servicePublicKey"],
        "world": pinned["world"],
    });
    serde_json::to_string(&value).map_err(|_| "invalid viewer config".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_continue_is_opt_in_and_exposes_only_world_and_key() {
        let config = r#"{"deploymentMode":"hosted_public_join"}"#;
        let missing = std::env::VarError::NotPresent;
        assert_eq!(
            configure_continue(config.into(), |_| Err(missing.clone())).unwrap(),
            config
        );
        let key = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[19; 32])
                .verifying_key()
                .to_bytes(),
        );
        let world = serde_json::json!({"world_id":"world","genesis_digest":"genesis"});
        let trust = serde_json::json!({"endpoint":"http://127.0.0.1:5180","service_public_key":key,"world":world}).to_string();
        let run = |config: &str, flag: &str, identity: &str, pin: &str, id: &str| {
            configure_continue(config.into(), |name| {
                Ok(match name {
                    "OASIS7_BROWSER_ORTHOGONAL_CONTINUE_ENABLED" => flag,
                    "OASIS7_HOSTED_IDENTITY_V2_ENABLED" => identity,
                    "OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST" => pin,
                    "OASIS7_HOSTED_WORLD_ID" => id,
                    _ => return Err(missing.clone()),
                }
                .to_owned())
            })
        };
        assert_eq!(run(config, "0", "", "", "").unwrap(), config);
        assert!(run(config, "true", "1", &trust, "world").is_err());
        assert!(run(config, "1", "0", &trust, "world").is_err());
        assert!(run(config, "1", "1", "{}", "world").is_err());
        assert!(run(config, "1", "1", &trust, "other").is_err());
        assert!(
            run(
                r#"{"deploymentMode":"trusted_local_only"}"#,
                "1",
                "1",
                &trust,
                "world"
            )
            .is_err()
        );
        let raw = run(config, "1", "1", &trust, "world").unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            value["orthogonalContinue"],
            serde_json::json!({"world":world,"servicePublicKey":key})
        );
    }
}
