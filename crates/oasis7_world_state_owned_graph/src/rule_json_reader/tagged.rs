use super::*;

pub(super) struct Tagged<'a> {
    pub(super) name: &'static str,
    pub(super) payload: Option<Input<'a>>,
    pub(super) kind: &'static str,
    pub(super) content: &'static str,
    pub(super) extra: Option<(Input<'a>, usize)>,
    pub(super) unknown: Option<&'a str>,
    pub(super) outer_fields: &'static [&'static str],
}
impl<'a> Tagged<'a> {
    pub(super) fn finish<T>(&self, result: Result<T>) -> Result<T> {
        let value = result?;
        if let Some((input, len)) = self.extra {
            return Err(extra_sequence(input, len, 2));
        }
        if let Some(unknown) = self.unknown {
            return Err(outer_unknown(unknown, self.outer_fields));
        }
        Ok(value)
    }
    pub(super) fn required_content(&self) -> Result<Input<'a>> {
        self.payload
            .ok_or_else(|| Error::missing_field(self.content))
    }
    pub(super) fn unit(&self) -> Result<()> {
        if self.kind == "internal" {
            if let Some(Input {
                value: Value::Array(values),
                offset,
                ..
            }) = self.payload
                && values.len() > offset
            {
                return Err(Error::invalid_length(
                    values.len() - offset,
                    &Expected("0 elements in sequence"),
                ));
            }
            return Ok(());
        }
        if self.payload.is_none() {
            return Ok(());
        }
        let input = self.payload.unwrap();
        if input.value.is_null()
            || input.content && input.value.as_object().is_some_and(|map| map.is_empty())
        {
            Ok(())
        } else {
            Err(invalid(input, "unit"))
        }
    }
}
pub(super) struct VariantIndex(pub(super) &'static [&'static str]);
impl<'de> de::DeserializeSeed<'de> for VariantIndex {
    type Value = usize;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<usize, D::Error> {
        d.deserialize_identifier(self)
    }
}
impl<'de> Visitor<'de> for VariantIndex {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("variant identifier")
    }
    fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<usize, E> {
        self.0
            .iter()
            .position(|name| *name == value)
            .ok_or_else(|| E::unknown_variant(value, self.0))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<usize, E> {
        if (value as u128) < self.0.len() as u128 {
            Ok(value as usize)
        } else {
            Err(E::invalid_value(
                de::Unexpected::Unsigned(value),
                &Expected(&format!("variant index 0 <= i < {}", self.0.len())),
            ))
        }
    }
}
struct VariantTag(&'static [&'static str]);
impl<'de> Visitor<'de> for VariantTag {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("string or map")
    }
    fn visit_enum<A: de::EnumAccess<'de>>(self, access: A) -> std::result::Result<usize, A::Error> {
        let (index, variant) = access.variant_seed(VariantIndex(self.0))?;
        de::VariantAccess::unit_variant(variant)?;
        Ok(index)
    }
}
fn variant(
    input: Input<'_>,
    names: &'static [&'static str],
    enum_name: &'static str,
    enum_value: bool,
) -> Result<usize> {
    if enum_value {
        if input.content {
            content::Borrowed(input.value).deserialize_enum(enum_name, names, VariantTag(names))
        } else {
            input
                .value
                .deserialize_enum(enum_name, names, VariantTag(names))
        }
    } else if input.content {
        de::DeserializeSeed::deserialize(VariantIndex(names), content::Borrowed(input.value))
    } else {
        de::DeserializeSeed::deserialize(VariantIndex(names), input.value)
    }
}
pub(super) fn outer_unknown(unknown: &str, fields: &'static [&'static str]) -> Error {
    struct ExpectedFields(&'static [&'static str]);
    impl de::Expected for ExpectedFields {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{:?} or {:?}", self.0[0], self.0[1])
        }
    }
    Error::invalid_value(de::Unexpected::Str(unknown), &ExpectedFields(fields))
}
pub(super) struct EnumSpec {
    pub(super) name: &'static str,
    pub(super) kind: &'static str,
    pub(super) tag: &'static str,
    pub(super) content: &'static str,
    pub(super) names: &'static [&'static str],
    pub(super) deny: bool,
    pub(super) outer_fields: &'static [&'static str],
}
pub(super) fn tagged<'a>(input: Input<'a>, spec: EnumSpec) -> Result<Tagged<'a>> {
    input.fields(&[spec.tag, spec.content])?;
    let EnumSpec {
        name,
        kind,
        tag,
        content,
        names,
        deny,
        outer_fields,
    } = spec;
    if kind == "external" {
        return match input.value {
            Value::String(_) => Ok(Tagged {
                name: names[variant(input, names, name, false)?],
                payload: None,
                kind,
                content,
                extra: None,
                unknown: None,
                outer_fields,
            }),
            Value::Object(map) if map.len() == 1 => {
                let (key, value) = map.iter().next().unwrap();
                let index = names
                    .iter()
                    .position(|v| *v == key)
                    .ok_or_else(|| Error::unknown_variant(key, names))?;
                Ok(Tagged {
                    name: names[index],
                    payload: Some(input.child(value)),
                    kind,
                    content,
                    extra: None,
                    unknown: None,
                    outer_fields,
                })
            }
            _ => Err(invalid(input, "string or map")),
        };
    }
    if input.value.is_number() && (input.content || kind == "internal") {
        return number::tagged(
            input,
            EnumSpec {
                name,
                kind,
                tag,
                content,
                names,
                deny,
                outer_fields,
            },
        );
    }
    match input.value {
        Value::Object(map) => {
            let mut index = None;
            let mut payload = None;
            let mut iter = map.iter();
            for (key, value) in iter.by_ref() {
                if key == tag {
                    index = Some(variant(
                        input.child(value),
                        names,
                        name,
                        kind == "adjacent",
                    )?);
                    if kind == "adjacent" && payload.is_some() {
                        break;
                    }
                } else if kind == "internal" {
                    input.child(value).content_check()?;
                } else if key == content {
                    let buffered = input.content || index.is_none();
                    if index.is_none() {
                        input.child(value).content_check()?;
                    }
                    payload = Some(Input {
                        value,
                        content: buffered,
                        ..input.child(value)
                    });
                    if index.is_some() {
                        break;
                    }
                } else if deny {
                    return Err(outer_unknown(key, outer_fields));
                }
            }
            let index = index.ok_or_else(|| Error::missing_field(tag))?;
            if kind == "internal" {
                return Ok(Tagged {
                    name: names[index],
                    payload: Some(Input {
                        content: true,
                        ..input
                    }),
                    kind,
                    content,
                    extra: None,
                    unknown: None,
                    outer_fields,
                });
            }
            input.variant_work(names)?;
            // Serde checks remaining outer fields only after its chosen payload
            // has decoded successfully. Value keys are already unique.
            let unknown = if deny {
                iter.next().map(|(key, _)| key.as_str())
            } else {
                None
            };
            Ok(Tagged {
                name: names[index],
                payload,
                kind,
                content,
                extra: None,
                unknown,
                outer_fields,
            })
        }
        Value::Array(all_values) => {
            let values = &all_values[input.offset..];
            if kind == "internal" {
                let Some(tag_value) = values.first() else {
                    return Err(Error::missing_field(tag));
                };
                let index = variant(input.child(tag_value), names, name, false)?;
                for value in &values[1..] {
                    input.child(value).content_check()?;
                }
                return Ok(Tagged {
                    name: names[index],
                    payload: Some(Input {
                        content: true,
                        offset: input.offset + 1,
                        ..input
                    }),
                    kind,
                    content,
                    extra: None,
                    unknown: None,
                    outer_fields,
                });
            }
            let expected = format!("adjacently tagged enum {name}");
            let Some(tag_value) = values.first() else {
                return Err(Error::invalid_length(0, &Expected(&expected)));
            };
            // Adjacent sequences use a variant identifier; only the map
            // representation uses an enum-valued tag.
            let index = variant(input.child(tag_value), names, name, false)?;
            let Some(value) = values.get(1) else {
                return Err(Error::invalid_length(1, &Expected(&expected)));
            };
            Ok(Tagged {
                name: names[index],
                payload: Some(input.child(value)),
                kind,
                content,
                unknown: None,
                outer_fields,
                extra: if values.len() > 2 {
                    Some((input, values.len()))
                } else {
                    None
                },
            })
        }
        _ => Err(invalid(
            input,
            &if kind == "internal" {
                format!("internally tagged enum {name}")
            } else {
                format!("adjacently tagged enum {name}")
            },
        )),
    }
}
