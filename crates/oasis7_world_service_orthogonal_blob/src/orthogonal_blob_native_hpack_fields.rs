//! Resolve streamed HPACK fields with the original table and header syntax.
use super::{
    super::HeaderBytes,
    hpack_wire::{Decoder, Error as WireError, Event, Indexing},
};
use bounded_h2::unbuffered::{
    HPACK_DYNAMIC_TABLE_BYTES, HpackDynamicTable, HpackHeaderError, HpackHeaderSyntax,
    HpackNameSyntax, HpackTableBlock, HpackValueSyntax, with_hpack_static_field,
};
use std::io;

const FIRST_DYNAMIC_INDEX: u32 = 62;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Indexed,
    Literal(Indexing),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field<'a> {
    Begin(Origin),
    Name(&'a [u8]),
    Value(&'a [u8]),
    End,
}

fn static_field<T>(index: u32, visit: impl FnOnce(&[u8], &[u8]) -> io::Result<T>) -> io::Result<T> {
    with_hpack_static_field(index as usize, visit).ok_or(io::ErrorKind::InvalidData)?
}

fn compression_error(error: WireError) -> io::Error {
    match error {
        WireError::Output(error) => error,
        _ => io::ErrorKind::InvalidData.into(),
    }
}

/// Scoped resolver using the borrowed native codecs and paid connection table.
pub(crate) struct NativeFieldBlock<'table, 'syntax, 'slot> {
    wire: Decoder,
    table: HpackTableBlock<'table, HeaderBytes<'slot>>,
    syntax: &'syntax HpackHeaderSyntax,
    pending: Option<PendingLiteral<'syntax>>,
}

struct PendingLiteral<'syntax> {
    syntax: LiteralSyntax<'syntax>,
    indexing: bool,
}

enum LiteralSyntax<'syntax> {
    Name(HpackNameSyntax<'syntax>),
    Value(Result<HpackValueSyntax<'syntax>, HpackHeaderError>),
}

impl<'table, 'syntax, 'slot> NativeFieldBlock<'table, 'syntax, 'slot> {
    pub(crate) fn new(
        table: &'table mut HpackDynamicTable<HeaderBytes<'slot>>,
        syntax: &'syntax HpackHeaderSyntax,
    ) -> io::Result<Self> {
        Ok(Self {
            wire: Decoder::new(HPACK_DYNAMIC_TABLE_BYTES as u32),
            table: table.begin_block().map_err(invalid_reference)?,
            syntax,
            pending: None,
        })
    }

    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        mut receive: impl FnMut(Field<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        let Self {
            wire,
            table,
            syntax,
            pending,
        } = self;
        let syntax = *syntax;
        wire.push(bytes, |event| match event {
            Event::Resize(size) => table.resize(size as usize).map_err(invalid_reference),
            Event::Indexed(index) => {
                let index = index.get();
                let mut emit = |name: &[u8], value: &[u8]| {
                    receive(Field::Begin(Origin::Indexed))?;
                    receive(Field::Name(name))?;
                    receive(Field::Value(value))?;
                    receive(Field::End)
                };
                if index < FIRST_DYNAMIC_INDEX {
                    static_field(index, emit)
                } else {
                    let (name, value) = table.get(index as usize).map_err(invalid_reference)?;
                    emit(name, value)
                }
            }
            Event::LiteralStart {
                name: Some(index),
                indexing,
            } => {
                let index = index.get();
                let retain = indexing == Indexing::Incremental;
                let value = if index < FIRST_DYNAMIC_INDEX {
                    static_field(index, |name, _| {
                        let value = prepare_reference(syntax, name, indexing, &mut receive)?;
                        if retain {
                            table.begin_literal().map_err(invalid_reference)?;
                            table.name(name).map_err(invalid_reference)?;
                        }
                        Ok(value)
                    })?
                } else {
                    let (name, _) = table.get(index as usize).map_err(invalid_reference)?;
                    let value = prepare_reference(syntax, name, indexing, &mut receive)?;
                    if retain {
                        table
                            .begin_indexed_name(index as usize)
                            .map_err(invalid_reference)?;
                    }
                    value
                };
                *pending = Some(PendingLiteral {
                    syntax: LiteralSyntax::Value(Ok(value)),
                    indexing: retain,
                });
                Ok(())
            }
            Event::LiteralStart {
                name: None,
                indexing,
            } => {
                let retain = indexing == Indexing::Incremental;
                receive(Field::Begin(Origin::Literal(indexing)))?;
                if retain {
                    table.begin_literal().map_err(invalid_reference)?;
                }
                *pending = Some(PendingLiteral {
                    syntax: LiteralSyntax::Name(syntax.begin_literal_name()),
                    indexing: retain,
                });
                Ok(())
            }
            Event::Name(octet) => {
                let Some(PendingLiteral {
                    syntax: LiteralSyntax::Name(name),
                    indexing,
                }) = pending.as_mut()
                else {
                    return Err(io::ErrorKind::InvalidData.into());
                };
                let bytes = std::slice::from_ref(&octet);
                name.feed(bytes);
                if *indexing {
                    table.name(bytes).map_err(invalid_reference)?;
                }
                receive(Field::Name(bytes))
            }
            Event::NameEnd => {
                let Some(PendingLiteral {
                    syntax: LiteralSyntax::Name(name),
                    indexing,
                }) = pending.take()
                else {
                    return Err(io::ErrorKind::InvalidData.into());
                };
                // Native h2 checks both strings before constructing a Header.
                // Preserve any name error while the value's wire codec runs.
                *pending = Some(PendingLiteral {
                    syntax: LiteralSyntax::Value(name.finish().map(|field| field.begin_value())),
                    indexing,
                });
                Ok(())
            }
            Event::Value(octet) => {
                let Some(PendingLiteral {
                    syntax: LiteralSyntax::Value(value),
                    indexing,
                }) = pending.as_mut()
                else {
                    return Err(io::ErrorKind::InvalidData.into());
                };
                let bytes = std::slice::from_ref(&octet);
                if let Ok(value) = value {
                    value.feed(bytes);
                }
                if *indexing {
                    table.value(bytes).map_err(invalid_reference)?;
                }
                receive(Field::Value(bytes))
            }
            Event::LiteralEnd => {
                let Some(PendingLiteral {
                    syntax: LiteralSyntax::Value(value),
                    indexing,
                }) = pending.take()
                else {
                    return Err(io::ErrorKind::InvalidData.into());
                };
                value
                    .map_err(invalid_reference)?
                    .finish()
                    .map_err(invalid_reference)?;
                if indexing {
                    table.finish_validated().map_err(invalid_reference)?;
                }
                receive(Field::End)
            }
        })
        .map_err(compression_error)
    }

    pub(crate) fn finish(self) -> io::Result<()> {
        self.wire.finish().map_err(compression_error)?;
        self.table.finish().map_err(invalid_reference)
    }
}

fn prepare_reference<'syntax>(
    syntax: &'syntax HpackHeaderSyntax,
    name: &[u8],
    indexing: Indexing,
    receive: &mut impl FnMut(Field<'_>) -> io::Result<()>,
) -> io::Result<HpackValueSyntax<'syntax>> {
    let value = syntax
        .prepare_indexed_name(name)
        .map_err(invalid_reference)?
        .begin_value();
    receive(Field::Begin(Origin::Literal(indexing)))?;
    receive(Field::Name(name))?;
    Ok(value)
}

fn invalid_reference(_: impl std::fmt::Debug) -> io::Error {
    io::ErrorKind::InvalidData.into()
}
