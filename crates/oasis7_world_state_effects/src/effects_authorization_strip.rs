use super::*;

// Keep the actual derived serializer (including all optional-field rules).
// The sole supported projection is omission of its outcome-only field; a
// future non-struct representation or inconsistent field count fails closed.
pub(super) struct WithoutResults<'a>(
    pub(super) &'a crate::capability_authorization::CapabilityRevocationState,
    pub(super) Option<&'a SessionRegistryCommitment<'a>>,
    pub(super) Option<&'a mixed::SelectedMap<'a, serde_json::Value>>,
);
impl Serialize for WithoutResults<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(StripSerializer {
            inner: serializer,
            projection: Projection::Revocation {
                results: !self.0.world_service_results.is_empty(),
                sessions: self.1,
                safe: self.2,
                retained_sessions: !self.0.session_delegations.is_empty(),
            },
        })
    }
}
#[derive(Clone, Copy)]
pub(super) enum Projection<'a> {
    Revocation {
        results: bool,
        safe: Option<&'a mixed::SelectedMap<'a, serde_json::Value>>,
        sessions: Option<&'a SessionRegistryCommitment<'a>>,
        retained_sessions: bool,
    },
    Receipt(&'a ReceiptClosure),
}
/// Prepared receipt fields only; all other audit fields remain borrowed.
pub struct ReceiptClosure {
    pub receipt_id: String,
    pub first: Option<String>,
    pub committed: std::collections::BTreeSet<String>,
}
pub(super) struct StripSerializer<'a, S> {
    pub(super) inner: S,
    pub(super) projection: Projection<'a>,
}
pub(super) struct StripStruct<'a, S> {
    inner: S,
    projection: Projection<'a>,
    seen: u8,
    remaining: usize,
}
impl<S: SerializeStruct> SerializeStruct for StripStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), Self::Error> {
        match self.projection {
            Projection::Revocation {
                safe: Some(rows), ..
            } if key == "safe_alternatives" => {
                if self.seen & 4 != 0 {
                    return Err(S::Error::custom("duplicate SafeAlternative commitment"));
                }
                self.seen |= 4;
                self.remaining = self
                    .remaining
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("SafeAlternative field count"))?;
                return self.inner.serialize_field(key, rows);
            }
            Projection::Revocation { results, .. } if key == "world_service_results" => {
                if !results || self.seen & 1 != 0 {
                    return Err(S::Error::custom("result projection shape"));
                }
                self.seen |= 1;
                return Ok(());
            }
            Projection::Revocation {
                sessions: Some(sessions),
                retained_sessions,
                ..
            } if key == "session_delegations" => {
                if !retained_sessions {
                    return Err(S::Error::custom("session projection shape"));
                }
                return self.session_field(sessions);
            }
            Projection::Receipt(closure) if key == "committed_effect_receipt_id" => {
                if self.seen & 1 != 0 {
                    return Err(S::Error::custom("receipt projection shape"));
                }
                self.seen |= 1;
                self.remaining = self
                    .remaining
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("projection field count"))?;
                return self.inner.serialize_field(key, &closure.first);
            }
            Projection::Receipt(closure) if key == "committed_effect_receipt_ids" => {
                if self.seen & 2 != 0 {
                    return Err(S::Error::custom("receipt projection shape"));
                }
                self.seen |= 2;
                self.remaining = self
                    .remaining
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("projection field count"))?;
                return self.inner.serialize_field(key, &closure.committed);
            }
            _ => {}
        }
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        self.inner.serialize_field(key, value)
    }
    fn skip_field(&mut self, key: &'static str) -> std::result::Result<(), Self::Error> {
        if let Projection::Revocation {
            sessions,
            retained_sessions,
            ..
        } = self.projection
        {
            if key == "world_service_results" {
                return Ok(());
            }
            if key == "session_delegations"
                && let Some(sessions) = sessions
            {
                if retained_sessions {
                    return Err(S::Error::custom("session projection shape"));
                }
                return self.session_field(sessions);
            }
        }
        self.inner.skip_field(key)
    }
    fn end(mut self) -> std::result::Result<Self::Ok, Self::Error> {
        let expected = match self.projection {
            Projection::Revocation {
                results,
                sessions,
                retained_sessions,
                safe,
            } => {
                // Serde implementations may omit a skipped struct field without
                // a callback. Canonical map ordering remains the codec's job.
                if !retained_sessions
                    && self.seen & 2 == 0
                    && let Some(sessions) = sessions
                {
                    self.session_field(sessions)?;
                }
                u8::from(results)
                    | (u8::from(sessions.is_some()) << 1)
                    | (u8::from(safe.is_some()) << 2)
            }
            Projection::Receipt(_) => 3,
        };
        if self.remaining != 0 || self.seen != expected {
            return Err(S::Error::custom("projection field count"));
        }
        self.inner.end()
    }
}
impl<S: SerializeStruct> StripStruct<'_, S> {
    fn session_field(
        &mut self,
        sessions: &SessionRegistryCommitment<'_>,
    ) -> std::result::Result<(), S::Error> {
        if self.seen & 2 != 0 {
            return Err(S::Error::custom("session projection shape"));
        }
        self.seen |= 2;
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        self.inner.serialize_field("session_delegations", sessions)
    }
}
impl<'a, S: serde::Serializer> serde::Serializer for StripSerializer<'a, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Impossible<S::Ok, S::Error>;
    type SerializeTuple = Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = Impossible<S::Ok, S::Error>;
    type SerializeMap = Impossible<S::Ok, S::Error>;
    type SerializeStruct = StripStruct<'a, S::SerializeStruct>;
    type SerializeStructVariant = Impossible<S::Ok, S::Error>;
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStruct, Self::Error> {
        let (removed, added) = match self.projection {
            Projection::Revocation {
                results,
                sessions,
                retained_sessions,
                ..
            } => (
                usize::from(results),
                usize::from(sessions.is_some() && !retained_sessions),
            ),
            Projection::Receipt(_) => (0, 0),
        };
        let remaining = len
            .checked_sub(removed)
            .and_then(|len| len.checked_add(added))
            .ok_or_else(|| S::Error::custom("projection field count"))?;
        Ok(StripStruct {
            inner: self.inner.serialize_struct(name, remaining)?,
            projection: self.projection,
            seen: 0,
            remaining,
        })
    }
    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
    fn serialize_bool(self, _: bool) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i8(self, _: i8) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i16(self, _: i16) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i32(self, _: i32) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i64(self, _: i64) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_i128(self, _: i128) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u8(self, _: u8) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u16(self, _: u16) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u32(self, _: u32) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u64(self, _: u64) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_u128(self, _: u128) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_f32(self, _: f32) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_f64(self, _: f64) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_char(self, _: char) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_str(self, _: &str) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_bytes(self, _: &[u8]) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_none(self) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_unit(self) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_unit_struct(self, _: &'static str) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_some<T: Serialize + ?Sized>(
        self,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_seq(
        self,
        _: Option<usize>,
    ) -> std::result::Result<Self::SerializeSeq, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_tuple(self, _: usize) -> std::result::Result<Self::SerializeTuple, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeTupleStruct, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeTupleVariant, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_map(
        self,
        _: Option<usize>,
    ) -> std::result::Result<Self::SerializeMap, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeStructVariant, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
    fn collect_str<T: std::fmt::Display + ?Sized>(
        self,
        _: &T,
    ) -> std::result::Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("revocation struct"))
    }
}
