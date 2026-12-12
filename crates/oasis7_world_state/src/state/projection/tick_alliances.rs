//! Serialize latest ordinary alliance rows in native canonical order.
use super::tick_material_replay::visit_sorted;
use super::{AllianceState, BTreeMap, Serialize, SerializeStruct, WorldState};
use serde::ser::SerializeMap;

type AllianceEdit<'a> = (&'a str, Option<&'a AllianceState>);

/// One strictly ordered final edit per alliance key. A missing value removes the row.
#[derive(Debug)]
pub struct TickAllianceRows<'a> {
    edits: &'a [AllianceEdit<'a>],
}

impl<'a> TickAllianceRows<'a> {
    pub fn new(edits: &'a [AllianceEdit<'a>]) -> Self {
        Self { edits }
    }

    pub(super) fn serialize<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "alliances",
            &Alliances {
                retained: &state.alliances,
                edits: self.edits,
            },
        )
    }
}

struct Alliances<'a> {
    retained: &'a BTreeMap<String, AllianceState>,
    edits: &'a [AllianceEdit<'a>],
}

impl Serialize for Alliances<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !self.edits.windows(2).all(|pair| pair[0].0 < pair[1].0) {
            return Err(serde::ser::Error::custom(
                "tick alliance keys must be strictly ordered",
            ));
        }
        let mut count = self.retained.len();
        for (key, row) in self.edits {
            match (self.retained.contains_key(*key), row.is_some()) {
                (true, false) => count -= 1,
                (false, true) => count += 1,
                _ => {}
            }
        }
        let mut output = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.retained.iter().map(|(key, row)| (key.as_str(), row)),
            self.edits.iter().copied(),
            |key, retained, edit| {
                if let Some(row) = edit.unwrap_or(retained) {
                    output.serialize_entry(key, row)?;
                }
                Ok(())
            },
        )?;
        output.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::WorldStateProjection;

    fn alliance(id: &str, members: &[&str]) -> AllianceState {
        AllianceState {
            alliance_id: id.into(),
            members: members.iter().map(|member| (*member).into()).collect(),
            charter: "original".into(),
            formed_by_agent_id: "a".into(),
            formed_at: 1,
        }
    }

    #[test]
    fn latest_alliance_edits_match_native_map_encoding() {
        let mut base = WorldState::default();
        for key in ["removed", "reopened", "untouched"] {
            base.alliances
                .insert(key.into(), alliance(key, &["a", "b"]));
        }
        let reopened = alliance("reopened", &["c", "b"]);
        let new = alliance("new", &["d", "e"]);
        let edits = [
            ("missing", None),
            ("new", Some(&new)),
            ("removed", None),
            ("reopened", Some(&reopened)),
        ];
        let mut expected = base.clone();
        expected.alliances.remove("removed").unwrap();
        expected.alliances.insert("new".into(), new.clone());
        expected
            .alliances
            .insert("reopened".into(), reopened.clone());
        let projection = WorldStateProjection::borrowed(&base)
            .with_tick_alliances(TickAllianceRows::new(&edits));
        assert_eq!(
            serde_cbor::to_vec(&projection).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );

        let invalid = [("reopened", Some(&reopened)), ("reopened", None)];
        let projection = WorldStateProjection::borrowed(&base)
            .with_tick_alliances(TickAllianceRows::new(&invalid));
        assert!(serde_cbor::to_vec(&projection).is_err());
    }
}
