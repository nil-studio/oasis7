//! Browser gameplay, optional BYOK and orthogonal Continue deployment gates and public trust pins.
//! The issuer seed stays zeroized here; only its public key reaches the config.

pub(super) fn configure_browser_game(config: String) -> Result<String, String> {
    let config = configure_continue(config, |key| std::env::var(key))?;
    configure_game_client(config, |key| std::env::var(key))
}

fn identity_v2_gate_active(
    get: &impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<bool, String> {
    match get("OASIS7_HOSTED_IDENTITY_V2_ENABLED").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("1") => Ok(true),
        Ok("0" | "false" | "") => Ok(false),
        _ => Err(
            "invalid identity v2 flag: OASIS7_HOSTED_IDENTITY_V2_ENABLED must be 1, 0, false, or empty"
                .into(),
        ),
    }
}

// Manual play signs the same commands via the existing participant, owner
// and browser executor gateways. These pins never enable any of the routes.
fn configure_game_client(
    config: String,
    get: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<String, String> {
    let map = match get("OASIS7_HOSTED_MAP_ENTRY_ENABLED").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => false,
        Ok("1") => true,
        _ => return Err("OASIS7_HOSTED_MAP_ENTRY_ENABLED must be 0 or 1".into()),
    };
    // The same map stays available during enrollment rollback. Neither
    // possession of a BYOK key nor a client-side preference selects it.
    if map {
        for flag in [
            "OASIS7_HOSTED_FORMAL_FIRST_FACTORY_ENABLED",
            "OASIS7_HOSTED_FORMAL_HANDOVER_ENABLED",
        ] {
            if get(flag).as_deref() != Ok("1") {
                return Err(format!("hosted map requires {flag}=1"));
            }
        }
    }
    let byok = match get("OASIS7_BROWSER_BYOK_ENABLED").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => false,
        Ok("1") => true,
        _ => return Err("OASIS7_BROWSER_BYOK_ENABLED must be 0 or 1".into()),
    };
    if !identity_v2_gate_active(&get)? {
        return if byok || map {
            Err("browser gameplay requires Hosted Identity v2".into())
        } else {
            Ok(config)
        };
    }
    for flag in [
        "OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED",
        "OASIS7_HOSTED_OWNER_CONTROL_ENABLED",
        "OASIS7_HOSTED_EXECUTOR_CONTROL_ENABLED",
    ] {
        if get(flag).as_deref() != Ok("1") {
            return if byok || map {
                Err(format!("browser gameplay requires {flag}=1"))
            } else {
                Ok(config)
            };
        }
    }
    let initial: serde_json::Value =
        serde_json::from_str(&config).map_err(|_| "invalid viewer config")?;
    if initial["deploymentMode"] != "hosted_public_join" {
        return if byok || map {
            Err("browser gameplay requires hosted public join".into())
        } else {
            Ok(config)
        };
    }
    let required = |name: &str| get(name).map_err(|_| format!("browser game requires {name}"));
    let trust = required("OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST")?;
    let config = super::super::viewer_runtime_config::enable_browser_game(&config, &trust)?;
    let mut value: serde_json::Value =
        serde_json::from_str(&config).map_err(|_| "invalid viewer config")?;
    match get("OASIS7_HOSTED_WORLD_ID") {
        Err(std::env::VarError::NotPresent) => {}
        Ok(id) if value["browserGameClient"]["world"]["world_id"] == id => {}
        _ => return Err("browser game world mismatch".into()),
    }
    let epoch = required("OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH")?
        .parse::<u64>()
        .map_err(|_| "invalid browser identity epoch")?;
    if epoch == 0 {
        return Err("invalid browser identity epoch".into());
    }
    let issuer = zeroize::Zeroizing::new(required("OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY")?);
    let seed = zeroize::Zeroizing::new(
        hex::decode(issuer.as_str()).map_err(|_| "invalid browser issuer")?,
    );
    let seed: &[u8; 32] = seed
        .as_slice()
        .try_into()
        .map_err(|_| "invalid browser issuer")?;
    if map {
        value["hostedMapEntry"] = serde_json::json!(true);
    }
    let client = &mut value["browserGameClient"];
    client["byokEnabled"] = serde_json::json!(byok);
    client["participantIssuerPublicKey"] = serde_json::json!(hex::encode(
        ed25519_dalek::SigningKey::from_bytes(seed)
            .verifying_key()
            .to_bytes()
    ));
    client["identity"] = serde_json::json!({
        "service_id": required("OASIS7_HOSTED_IDENTITY_SERVICE_ID")?,
        "environment_id": required("OASIS7_HOSTED_IDENTITY_ENVIRONMENT")?,
        "instance_epoch": epoch.to_string(),
    });
    serde_json::to_string(&value).map_err(|_| "invalid viewer config".into())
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
    if value["deploymentMode"] != "hosted_public_join" || !identity_v2_gate_active(&get)? {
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
    fn browser_manual_play_requires_existing_gateway_pins_without_enabling_byok() {
        let config = r#"{"deploymentMode":"hosted_public_join"}"#;
        let local = r#"{"deploymentMode":"trusted_local_only"}"#;
        let key = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[19; 32])
                .verifying_key()
                .to_bytes(),
        );
        let trust = serde_json::json!({
            "endpoint":"http://127.0.0.1:5180",
            "service_public_key":key,
            "world":{"world_id":"world","genesis_digest":"genesis"},
        })
        .to_string();
        let issuer = hex::encode([11; 32]);
        let flags = [
            "OASIS7_HOSTED_IDENTITY_V2_ENABLED",
            "OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED",
            "OASIS7_HOSTED_OWNER_CONTROL_ENABLED",
            "OASIS7_HOSTED_EXECUTOR_CONTROL_ENABLED",
        ];
        let run_map =
            |base: &str, byok: Option<&str>, map: Option<&str>, change: &str, replacement: &str| {
                configure_game_client(base.into(), |name| {
                    let missing = std::env::VarError::NotPresent;
                    Ok(match name {
                        _ if name == change => replacement,
                        "OASIS7_HOSTED_MAP_ENTRY_ENABLED" => map.ok_or(missing)?,
                        "OASIS7_HOSTED_FORMAL_FIRST_FACTORY_ENABLED"
                        | "OASIS7_HOSTED_FORMAL_HANDOVER_ENABLED" => "1",
                        "OASIS7_BROWSER_BYOK_ENABLED" => byok.ok_or(missing)?,
                        _ if flags.contains(&name) => "1",
                        "OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST" => trust.as_str(),
                        "OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY" => issuer.as_str(),
                        "OASIS7_HOSTED_IDENTITY_SERVICE_ID" => "identity",
                        "OASIS7_HOSTED_IDENTITY_ENVIRONMENT" => "test",
                        "OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH" => "7",
                        "OASIS7_HOSTED_WORLD_ID" => "world",
                        _ => return Err(missing),
                    }
                    .to_owned())
                })
            };
        let run = |base: &str, byok: Option<&str>, change: &str, replacement: &str| {
            run_map(base, byok, None, change, replacement)
        };
        for switch in [None, Some("0"), Some("1")] {
            for byok in [None, Some("1")] {
                let raw = run_map(config, byok, switch, "", "").unwrap();
                let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(parsed["hostedMapEntry"] == true, switch == Some("1"));
                assert_eq!(
                    parsed["browserGameClient"]["byokEnabled"] == true,
                    byok == Some("1")
                );
                assert!(!raw.contains(&issuer));
            }
        }
        assert!(run_map(local, None, Some("1"), "", "").is_err());
        assert!(run_map(config, None, Some("yes"), "", "").is_err());
        for flag in flags.into_iter().chain([
            "OASIS7_HOSTED_FORMAL_FIRST_FACTORY_ENABLED",
            "OASIS7_HOSTED_FORMAL_HANDOVER_ENABLED",
        ]) {
            assert!(run_map(config, None, Some("1"), flag, "0").is_err());
        }
        assert_eq!(run(local, None, "", "").unwrap(), local);
        assert!(run(local, Some("1"), "", "").is_err());
        assert!(run(config, Some("true"), "", "").is_err());
        for flag in flags {
            assert_eq!(run(config, None, flag, "0").unwrap(), config);
            assert!(run(config, Some("1"), flag, "0").is_err());
        }
        for (name, bad) in [
            ("OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST", "{}"),
            ("OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY", ""),
            ("OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH", "0"),
            ("OASIS7_HOSTED_WORLD_ID", "different"),
        ] {
            assert!(run(config, Some("0"), name, bad).is_err());
        }
        for byok in [None, Some("0"), Some("1")] {
            let raw = run(config, byok, "", "").unwrap();
            assert!(!raw.contains(&issuer) && !raw.contains("127.0.0.1"));
            let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let client = &value["browserGameClient"];
            assert_eq!(client["byokEnabled"], byok == Some("1"));
            assert_eq!(client["endpoint"], "/api/public/hosted-account/v2");
            assert_eq!(client["world"]["world_id"], "world");
            assert_eq!(client["servicePublicKey"], key);
            assert_eq!(client["identity"]["instance_epoch"], "7");
            assert!(value.get("orthogonalContinue").is_none());
        }
    }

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
        for identity in [Some("1"), None] {
            let raw = configure_continue(config.into(), |name| {
                Ok(match name {
                    "OASIS7_BROWSER_ORTHOGONAL_CONTINUE_ENABLED" => "1",
                    "OASIS7_HOSTED_IDENTITY_V2_ENABLED" => {
                        identity.ok_or_else(|| missing.clone())?
                    }
                    "OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST" => &trust,
                    "OASIS7_HOSTED_WORLD_ID" => "world",
                    _ => return Err(missing.clone()),
                }
                .to_owned())
            })
            .unwrap();
            let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(
                value["orthogonalContinue"],
                serde_json::json!({"world":world,"servicePublicKey":key})
            );
        }
    }
}
