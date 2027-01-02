//! Read-only owner energy projection. Pin one owner, tick, claim, resolved
//! facility ID and site, catalog spec and ordered build costs. Use exact
//! interned keys, never trimmed IDs. Host keeps the original display fields,
//! diagnostic strings, payment, authorization and all reads. Errors abort.
//! A null row is a paid miss or the exhausted cursor, never a failed read.
//!
//! Quote reads construction power before power.generation_settlement Profile.
//! Retain its catalog generation entry. Probe built, then scan pending values
//! even when built. Always finish industrial.build_progression and pass its
//! actual terminal result. Occupied suppresses the blocker, not the unlock
//! flag. Only ReadBuilder continues, with unlocked true even on later failure.
//!
//! Check the registered profile against the actual candidate spec. Its two
//! distinct canonical tags are already lowercase. Walk every raw profile tag
//! with an initially empty mask. Reopen the construction row only on ReadPower.
//! Keep the original site location for every subsequent read. Electricity uses
//! the earlier owner balance and quoted cost. Material reads use only the
//! owner's agent ledger. No result here permits construction or spending.
use serde::{Deserialize, Serialize};

type Key = u64;
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Plant {
    Thermal,
    Radiation,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Generation {
    NotPowerPlant {},
    Profile {
        plant: Plant,
        #[serde(deserialize_with = "Option::deserialize")]
        fuel_kind: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Progression {
    Allow {},
    BlockBuilder {},
    BlockLegacy {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    factory: Key,
    tier: u8,
    slots: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Construction {
    factory: Key,
    active: bool,
    revision: u64,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    site: Key,
    owner: Key,
    active: bool,
    chunk_ready: bool,
    revision: u64,
    location: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    location: Key,
    active: bool,
    revision: u64,
    effective_at: u64,
}

impl Anchor {
    fn valid(&self, location: Key, now: u64) -> bool {
        self.location == location && self.active && self.revision != 0 && self.effective_at <= now
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    agent: Key,
    anchor: Anchor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    material: Key,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Quote {
        #[serde(deserialize_with = "Option::deserialize")]
        registered: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        catalog: Option<i64>,
    },
    Generation { profile: Generation },
    Build {
        built: bool,
        factory: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Key>,
    },
    Progression {
        built: bool,
        in_flight: bool,
        result: Progression,
    },
    Builder {
        present: bool,
    },
    Retired {
        present: bool,
    },
    Profile {
        spec: Profile,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Profile>,
    },
    Tag {
        expected: [String; 2],
        mask: u8,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<String>,
    },
    Power {
        factory: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Construction>,
    },
    Site {
        site: Key,
        builder: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Site>,
    },
    Authorized {
        builder: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Key>,
    },
    Anchor {
        location: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Anchor>,
    },
    Position {
        builder: Key,
        location: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Position>,
    },
    Electricity {
        required: i64,
        available: i64,
    },
    Stack {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Stack>,
    },
    Balance {
        material: Key,
        required: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<i64>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadGeneration { cost: i64 },
    ReadBuilt {
        plant: Option<Plant>,
        fuel_kind: Option<String>,
    },
    NextBuild,
    ReadProgression { built: bool, in_flight: bool },
    Occupied { unlocked: bool },
    BlockBuilder,
    BlockLegacy,
    ReadBuilder,
    BuilderUnknown,
    ReadRetired,
    Retired,
    ReadProfile,
    ProfileMissing,
    IdentityMismatch,
    TierMismatch,
    SlotsMismatch,
    TagsMismatch,
    NextTag { mask: u8 },
    ReadPower,
    PowerMissing,
    PowerInactive,
    ReadSite,
    SiteMissing,
    SiteInactive,
    NextAuthorized,
    Unauthorized,
    ReadAnchor,
    AnchorMissing,
    AnchorInactive,
    ReadPosition,
    PositionMissing,
    PositionMismatch,
    CheckElectricity,
    ShortElectricity { required: i64, available: i64 },
    NextStack,
    ReadBalance { material: Key, required: i64 },
    ShortMaterial {
        material: Key,
        required: i64,
        available: i64,
    },
    Ready,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Progression as P;
    match input {
        I::Quote { registered, catalog } => ReadGeneration {
            cost: registered.or(catalog).unwrap_or(0),
        },
        I::Generation { profile } => match profile {
            Generation::NotPowerPlant {} => ReadBuilt { plant: None, fuel_kind: None },
            Generation::Profile { plant, fuel_kind } => ReadBuilt { plant: Some(plant), fuel_kind },
        },
        I::Build { built, factory, row } => match row {
            Some(id) if id != factory => NextBuild,
            _ => ReadProgression { built, in_flight: row.is_some() },
        },
        I::Progression { built, in_flight, result } if built || in_flight => Occupied {
            unlocked: matches!(result, P::Allow {}),
        },
        I::Progression { result, .. } => match result {
            P::Allow {} => ReadBuilder,
            P::BlockBuilder {} => BlockBuilder,
            P::BlockLegacy {} => BlockLegacy,
        },
        I::Builder { present: false } => BuilderUnknown,
        I::Builder { present: true } => ReadRetired,
        I::Retired { present: true } => Retired,
        I::Retired { present: false } => ReadProfile,
        I::Profile { spec, row } => match row {
            None => ProfileMissing,
            Some(p) if p.factory != spec.factory => IdentityMismatch,
            Some(p) if p.tier != spec.tier => TierMismatch,
            Some(p) if p.slots != spec.slots => SlotsMismatch,
            Some(_) => NextTag { mask: 0 },
        },
        I::Tag { row: None, mask: 3, .. } => ReadPower,
        I::Tag { row: None, .. } => TagsMismatch,
        I::Tag { expected, mask, row: Some(raw) } => {
            let tag = raw.trim();
            let bit = if tag.is_empty() {
                0
            } else if tag.eq_ignore_ascii_case(&expected[0]) {
                1
            } else if tag.eq_ignore_ascii_case(&expected[1]) {
                2
            } else {
                4
            };
            NextTag { mask: mask | bit }
        }
        I::Power { factory, row } => match row {
            None => PowerMissing,
            Some(p) if p.factory == factory && p.active && p.revision != 0 && p.amount >= 0 => {
                ReadSite
            }
            Some(_) => PowerInactive,
        },
        I::Site { site, builder, row } => {
            let Some(s) = row else {
                return SiteMissing;
            };
            if s.site != site
                || !s.active
                || !s.chunk_ready
                || s.revision == 0
                || s.location.trim().is_empty()
            {
                SiteInactive
            } else if s.owner == builder {
                ReadAnchor
            } else {
                NextAuthorized
            }
        }
        I::Authorized { builder, row } => match row {
            None => Unauthorized,
            Some(id) if id == builder => ReadAnchor,
            Some(_) => NextAuthorized,
        },
        I::Anchor { location, now, row } => match row {
            None => AnchorMissing,
            Some(a) if a.valid(location, now) => ReadPosition,
            Some(_) => AnchorInactive,
        },
        I::Position { builder, location, now, row } => match row {
            None => PositionMissing,
            Some(p) if p.agent == builder && p.anchor.valid(location, now) => CheckElectricity,
            Some(_) => PositionMismatch,
        },
        I::Electricity { required, available } if available < required => {
            ShortElectricity { required, available }
        }
        I::Electricity { .. } => NextStack,
        I::Stack { row: None } => Ready,
        I::Stack { row: Some(s) } => ReadBalance { material: s.material, required: s.amount },
        I::Balance { material, required, available } => {
            let available = available.unwrap_or(0);
            if available < required {
                ShortMaterial { material, required, available }
            } else {
                NextStack
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(input: Value) -> Value {
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let request: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(request)).unwrap()
    }

    #[test]
    fn quote_precedes_authority_checks() {
        let cases = [(Some(-1), Some(6), -1), (None, Some(4), 4), (None, None, 0)];
        for (registered, catalog, cost) in cases {
            let out = run(json!({"kind":"quote","registered":registered,"catalog":catalog}));
            assert_eq!(out, json!({"kind":"read_generation","cost":cost}));
        }
    }

    #[test]
    fn even_built_scans_until_first_pending_match() {
        let step = |row: Option<u64>| {
            run(json!({"kind":"build","built":true,"factory":1,"row":row}))
        };
        assert_eq!(step(Some(2))["kind"], "next_build");
        assert_eq!(step(Some(1))["in_flight"], true);
        assert_eq!(step(None)["in_flight"], false);
    }

    #[test]
    fn occupancy_suppresses_blocker_but_not_lock() {
        let step = |built, in_flight, kind| {
            run(json!({
                "kind":"progression","built":built,"in_flight":in_flight,"result":{"kind":kind}
            }))
        };
        for kind in ["block_builder", "block_legacy"] {
            assert_eq!(step(false, false, kind)["kind"], kind);
            let occupied = json!({"kind":"occupied","unlocked":false});
            assert_eq!(step(false, true, kind), occupied);
            assert_eq!(step(true, false, kind), occupied);
        }
        assert_eq!(step(true, true, "allow")["unlocked"], true);
        assert_eq!(step(false, false, "allow")["kind"], "read_builder");
    }

    #[test]
    fn profile_scalar_order_precedes_tags() {
        let spec = json!({"factory":1,"tier":2,"slots":1});
        let check = |factory, tier| {
            run(json!({
                "kind":"profile","spec":spec,"row":{"factory":factory,"tier":tier,"slots":2}
            }))
        };
        assert_eq!(check(2, 1)["kind"], "identity_mismatch");
        assert_eq!(check(1, 1)["kind"], "tier_mismatch");
        assert_eq!(check(1, 2)["kind"], "slots_mismatch");
    }

    #[test]
    fn tag_set_ignores_spaces_duplicates_and_ascii_case_only() {
        let tag = |mask, row: Option<&str>| {
            run(json!({"kind":"tag","expected":["miner","extraction"],"mask":mask,"row":row}))
        };
        let mut mask = json!(0);
        for row in [" EXTRACTION ", " ", "miner", "Miner"] {
            mask = tag(mask, Some(row))["mask"].clone();
        }
        assert_eq!(tag(mask.clone(), None)["kind"], "read_power");
        let bad = tag(mask, Some("m\u{130}ner"));
        assert_eq!(tag(bad["mask"].clone(), None)["kind"], "tags_mismatch");
    }

    #[test]
    fn catalog_price_never_substitutes_for_registration() {
        let missing = run(json!({"kind":"power","factory":1,"row":null}));
        assert_eq!(missing["kind"], "power_missing");
        let step = |amount| {
            run(json!({
                "kind":"power","factory":1,
                "row":{"factory":1,"revision":1,"active":true,"amount":amount}
            }))
        };
        assert_eq!(step(-1)["kind"], "power_inactive");
        assert_eq!(step(0)["kind"], "read_site");
    }

    #[test]
    fn only_nonowners_visit_authorized_rows() {
        let step = |owner, location| {
            run(json!({
                "kind":"site","site":2,"builder":3,"row":{"site":2,"owner":owner,
                "location":location,"active":true,"chunk_ready":true,"revision":1}
            }))
        };
        assert_eq!(step(3, " ")["kind"], "site_inactive");
        assert_eq!(step(3, "x")["kind"], "read_anchor");
        assert_eq!(step(4, "x")["kind"], "next_authorized");
        let no = run(json!({"kind":"authorized","builder":3,"row":null}));
        assert_eq!(no["kind"], "unauthorized");
    }

    #[test]
    fn location_binding_is_inclusive_and_exact() {
        let check = |agent, location, now| {
            run(json!({
                "kind":"position","builder":3,"location":4,"now":now,"row":{
                    "agent":agent,
                    "anchor":{"active":true,"location":location,"revision":1,"effective_at":5}
                }
            }))
        };
        assert_eq!(check(3, 4, 4)["kind"], "position_mismatch");
        assert_eq!(check(2, 4, 5)["kind"], "position_mismatch");
        assert_eq!(check(3, 6, 5)["kind"], "position_mismatch");
        assert_eq!(check(3, 4, 5)["kind"], "check_electricity");
    }

    #[test]
    fn electricity_then_raw_signed_material_balances() {
        let power = run(json!({"kind":"electricity","required":6,"available":5}));
        assert_eq!(power["kind"], "short_electricity");
        let read = |available: Option<i64>| {
            run(json!({"kind":"balance","material":2,"required":8,"available":available}))
        };
        assert_eq!(read(None)["available"], 0);
        assert_eq!(read(Some(i64::MIN))["available"], i64::MIN);
        assert_eq!(read(Some(8))["kind"], "next_stack");
        assert_eq!(run(json!({"kind":"stack","row":null}))["kind"], "ready");
    }

    #[test]
    fn no_implied_exhaustion_or_admission() {
        for input in [
            json!({"kind":"build","built":false,"factory":1}),
            json!({"kind":"stack","row":null,"allow":true}),
            json!({
                "kind":"progression","built":false,"in_flight":false,"result":{"kind":"read_claim"}
            }),
        ] {
            assert!(serde_json::from_value::<Input>(input).is_err());
        }
    }
}
