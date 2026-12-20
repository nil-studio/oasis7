//! Frame-spanning orchestration of the original h2 HPACK lexical primitives.
use crate::orthogonal_blob::{BlobProvider, Result as BlobResult};
use crate::orthogonal_blob_read_http::{Admission, HeaderBytes, header_admission::SLOTS};
use bounded_h2::unbuffered::{
    HpackHead, HpackHeadDecoder, HpackHeadError, HpackHeaderSyntax, HpackHuffmanFeedError,
    HpackHuffmanString, HpackInteger, HpackIntegerError, HpackRepresentation,
};
use oasis7_cas::verified_retention::RetentionError;
use oasis7_proto::memory_budget::OrdinaryReservation;
use oasis7_transport_storage::Account;
use std::{io, mem, num::NonZeroU32};

/// Shared HPACK grammar prepared before the bounded listener accepts input.
pub(crate) struct PaidHeaderSyntax {
    syntax: HpackHeaderSyntax,
    tables: Account,
    _retained: OrdinaryReservation,
}

impl PaidHeaderSyntax {
    // Locked http/bytes probe one octet at a time. This allowance covers the
    // transient constructor scratch while the inline bitsets remain charged.
    const PROBE_WORKSPACE: usize = 512;

    fn table_bytes() -> usize {
        Account::prepaid_control_bytes() + SLOTS * bounded_h2::unbuffered::HPACK_DYNAMIC_TABLE_BYTES
    }

    #[cfg(test)]
    pub(crate) fn table_balance(&self) -> (usize, usize) {
        self.tables
            .prepaid_remaining()
            .expect("prepaid HPACK tables")
    }

    pub(crate) fn retained_bytes() -> usize {
        mem::size_of::<Self>() + Self::table_bytes()
    }

    pub(crate) fn startup_bytes() -> usize {
        Self::retained_bytes() + Self::PROBE_WORKSPACE
    }

    pub(crate) fn prepare(provider: &BlobProvider) -> BlobResult<Self> {
        let mut retained = provider.reserve_transport_ordinary(Self::startup_bytes())?;
        let probe = retained
            .split(Self::PROBE_WORKSPACE)
            .map_err(|_| RetentionError::Backpressure)?;
        let credit = retained
            .split(Self::table_bytes())
            .map_err(|_| RetentionError::Backpressure)?;
        let tables = provider
            .transport_account(credit)
            .map_err(|_| RetentionError::Backpressure)?;
        let syntax = HpackHeaderSyntax::probe();
        drop(probe);
        Ok(Self {
            syntax,
            tables,
            _retained: retained,
        })
    }

    pub(crate) fn table<'slot>(
        &self,
        slot: &'slot Admission<'_>,
    ) -> io::Result<HeaderBytes<'slot>> {
        slot.hpack_table_buffer(&self.tables)
            .map_err(|_| io::ErrorKind::OutOfMemory.into())
    }

    pub(crate) fn syntax(&self) -> &HpackHeaderSyntax {
        &self.syntax
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Indexing {
    Incremental,
    Without,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    Indexed(NonZeroU32),
    Resize(u32),
    LiteralStart {
        name: Option<NonZeroU32>,
        indexing: Indexing,
    },
    Name(u8),
    NameEnd,
    Value(u8),
    LiteralEnd,
}

#[derive(Debug)]
pub(crate) enum Error {
    Representation,
    IndexZero,
    TableSize,
    IntegerOverflow,
    Huffman,
    Incomplete,
    Output(io::Error),
}

#[derive(Clone, Copy)]
enum Part {
    Name,
    Value,
}

enum Encoding {
    Plain,
    Huffman(HpackHuffmanString),
    InvalidHuffman,
}

enum State {
    Representation,
    Head(HpackHeadDecoder),
    StringPrefix(Part),
    StringLength {
        part: Part,
        huffman: bool,
        integer: HpackInteger,
    },
    StringData {
        part: Part,
        remaining: usize,
        encoding: Encoding,
    },
    Failed,
}

/// One HPACK block's placement and framed string progress. Field validation
/// and table resolution belong to the block's consumer.
pub(crate) struct Decoder {
    state: State,
    maximum_table_size: u32,
    resize_allowed: bool,
}

impl Decoder {
    pub(crate) fn new(maximum_table_size: u32) -> Self {
        Self {
            state: State::Representation,
            maximum_table_size,
            resize_allowed: true,
        }
    }

    pub(crate) fn push(
        &mut self,
        fragment: &[u8],
        mut receive: impl FnMut(Event) -> io::Result<()>,
    ) -> Result<(), Error> {
        if matches!(self.state, State::Failed) {
            return Err(Error::Incomplete);
        }
        let mut emit = |event| receive(event).map_err(Error::Output);
        for &byte in fragment {
            let state = mem::replace(&mut self.state, State::Failed);
            self.state = self.step(state, byte, &mut emit)?;
        }
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<(), Error> {
        if matches!(self.state, State::Representation) {
            Ok(())
        } else {
            Err(Error::Incomplete)
        }
    }

    fn step(
        &mut self,
        state: State,
        byte: u8,
        emit: &mut impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<State, Error> {
        match state {
            State::Representation => {
                let head = HpackHeadDecoder::new(byte).map_err(head_error)?;
                if head.representation() == HpackRepresentation::SizeUpdate {
                    if !self.resize_allowed {
                        return Err(Error::TableSize);
                    }
                } else {
                    self.resize_allowed = false;
                }
                self.feed_head(head, &[], emit)
            }
            State::Head(head) => self.feed_head(head, &[byte], emit),
            State::StringPrefix(part) => Self::feed_length(
                part,
                byte & 0x80 != 0,
                HpackInteger::new(7).map_err(integer_error)?,
                byte,
                emit,
            ),
            State::StringLength {
                part,
                huffman,
                integer,
            } => Self::feed_length(part, huffman, integer, byte, emit),
            State::StringData {
                part,
                remaining,
                encoding,
            } => Self::feed_string(part, remaining, encoding, byte, emit),
            State::Failed => Err(Error::Incomplete),
        }
    }

    fn feed_head(
        &self,
        mut decoder: HpackHeadDecoder,
        continuation: &[u8],
        emit: &mut impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<State, Error> {
        match decoder.feed(continuation).map_err(head_error)? {
            (_, Some(head)) => self.complete_head(head, emit),
            (_, None) => Ok(State::Head(decoder)),
        }
    }

    fn complete_head(
        &self,
        head: HpackHead,
        emit: &mut impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<State, Error> {
        let value = u32::try_from(head.argument()).map_err(|_| Error::IntegerOverflow)?;
        match head.representation() {
            HpackRepresentation::Indexed => {
                emit(Event::Indexed(
                    NonZeroU32::new(value).ok_or(Error::IndexZero)?,
                ))?;
                Ok(State::Representation)
            }
            HpackRepresentation::SizeUpdate => {
                if value > self.maximum_table_size {
                    return Err(Error::TableSize);
                }
                emit(Event::Resize(value))?;
                Ok(State::Representation)
            }
            representation => {
                let indexing = match representation {
                    HpackRepresentation::LiteralWithIndexing => Indexing::Incremental,
                    HpackRepresentation::LiteralWithoutIndexing => Indexing::Without,
                    HpackRepresentation::LiteralNeverIndexed => Indexing::Never,
                    _ => return Err(Error::Representation),
                };
                let name = NonZeroU32::new(value);
                emit(Event::LiteralStart { name, indexing })?;
                Ok(State::StringPrefix(if name.is_some() {
                    Part::Value
                } else {
                    Part::Name
                }))
            }
        }
    }

    fn feed_length(
        part: Part,
        huffman: bool,
        mut integer: HpackInteger,
        byte: u8,
        emit: &mut impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<State, Error> {
        match integer.feed(&[byte]).map_err(integer_error)? {
            (_, None) => Ok(State::StringLength {
                part,
                huffman,
                integer,
            }),
            (_, Some(0)) => Self::string_complete(part, emit),
            (_, Some(remaining)) => {
                let encoding = if huffman {
                    Encoding::Huffman(HpackHuffmanString::new(remaining))
                } else {
                    Encoding::Plain
                };
                Ok(State::StringData {
                    part,
                    remaining,
                    encoding,
                })
            }
        }
    }

    fn feed_string(
        part: Part,
        remaining: usize,
        encoding: Encoding,
        byte: u8,
        emit: &mut impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<State, Error> {
        let event = match part {
            Part::Name => Event::Name,
            Part::Value => Event::Value,
        };
        let encoding = match encoding {
            Encoding::Plain => {
                emit(event(byte))?;
                Encoding::Plain
            }
            Encoding::Huffman(mut decoder) => match decoder.feed(&[byte], |byte| emit(event(byte)))
            {
                Ok(_) => Encoding::Huffman(decoder),
                Err(HpackHuffmanFeedError::Output(error)) => return Err(error),
                // Native h2 checks the declared string fits before inspecting
                // Huffman data. Drain precisely its remaining octets before
                // exposing a code error, so an early END_HEADERS is incomplete.
                Err(HpackHuffmanFeedError::Decode(_)) => Encoding::InvalidHuffman,
            },
            Encoding::InvalidHuffman => Encoding::InvalidHuffman,
        };
        if remaining == 1 {
            match encoding {
                Encoding::Plain => (),
                Encoding::Huffman(decoder) => decoder.finish().map_err(|_| Error::Huffman)?,
                Encoding::InvalidHuffman => return Err(Error::Huffman),
            }
            Self::string_complete(part, emit)
        } else {
            Ok(State::StringData {
                part,
                remaining: remaining - 1,
                encoding,
            })
        }
    }

    fn string_complete(
        part: Part,
        emit: &mut impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<State, Error> {
        match part {
            Part::Name => {
                emit(Event::NameEnd)?;
                Ok(State::StringPrefix(Part::Value))
            }
            Part::Value => {
                emit(Event::LiteralEnd)?;
                Ok(State::Representation)
            }
        }
    }
}

fn head_error(error: HpackHeadError) -> Error {
    match error {
        HpackHeadError::InvalidRepresentation => Error::Representation,
        HpackHeadError::InvalidIndex => Error::IndexZero,
        HpackHeadError::Integer(error) => integer_error(error),
    }
}

fn integer_error(error: HpackIntegerError) -> Error {
    match error {
        HpackIntegerError::InvalidPrefix => Error::Representation,
        HpackIntegerError::Overflow => Error::IntegerOverflow,
        HpackIntegerError::Incomplete => Error::Incomplete,
    }
}
