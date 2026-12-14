//! Substitute only debited balances in original canonical map order.
use super::*;
use crate::world_rules::{EmergencyRestrictedPowerV1, EmergencySupplyStateV1};

pub(super) struct Supply<'a> {
    pub(super) registration: &'a crate::world_rules::TickSupplyChanges<'a>,
    pub(super) base: &'a EmergencySupplyStateV1,
    pub(super) edits: &'a BTreeMap<String, i64>,
}
impl Serialize for Supply<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let EmergencySupplyStateV1 {
            world_id,
            minimum_services,
            region_lineages,
            observations,
            observation_interval_coverage,
            overflowed_windows,
            services,
            evidence,
            authorizations,
            batches,
            needs,
            reviews,
            restricted_power,
        } = self.base;
        let mut output = serializer.serialize_struct("EmergencySupplyStateV1", 13)?;
        macro_rules! fields {
            ($($name:ident),*) => {$(output.serialize_field(stringify!($name), $name)?;)*};
        }
        output.serialize_field("world_id", &self.registration.world.or(world_id.as_ref()))?;
        output.serialize_field(
            "minimum_services",
            &Overlay(minimum_services, Some(&self.registration.minimum)),
        )?;
        output.serialize_field(
            "region_lineages",
            &Overlay(region_lineages, Some(&self.registration.regions)),
        )?;
        fields!(
            observations,
            observation_interval_coverage,
            overflowed_windows,
            services,
            evidence,
            authorizations,
            batches,
            needs,
            reviews
        );
        output.serialize_field("restricted_power", &Balances(restricted_power, self.edits))?;
        output.end()
    }
}
struct Balances<'a>(
    &'a BTreeMap<String, EmergencyRestrictedPowerV1>,
    &'a BTreeMap<String, i64>,
);
impl Serialize for Balances<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename = "EmergencyRestrictedPowerV1")]
        struct Row<'a> {
            beneficiary_id: &'a str,
            obligation_id: &'a str,
            interval_start: u64,
            remaining: i64,
            delivered: i64,
        }
        let mut edits = self.1.iter().peekable();
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, power) in self.0 {
            if let Some((_, &remaining)) = edits.next_if(|(id, _)| *id == key) {
                let EmergencyRestrictedPowerV1 {
                    beneficiary_id,
                    obligation_id,
                    interval_start,
                    remaining: previous,
                    delivered,
                } = power;
                if !(0..=*previous).contains(&remaining) {
                    return Err(serde::ser::Error::custom("invalid emergency power debit"));
                }
                map.serialize_entry(
                    key,
                    &Row {
                        beneficiary_id,
                        obligation_id,
                        interval_start: *interval_start,
                        remaining,
                        delivered: *delivered,
                    },
                )?;
            } else {
                map.serialize_entry(key, power)?;
            }
        }
        if edits.next().is_some() {
            return Err(serde::ser::Error::custom("unknown emergency power row"));
        }
        map.end()
    }
}
