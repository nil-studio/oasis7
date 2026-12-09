mod decoder;
mod encoder;
pub(crate) mod header;
pub(crate) mod huffman;
mod table;

#[cfg(test)]
mod test;

pub(crate) use self::decoder::{
    require_table_index, static_header, IntegerDecoder, FIRST_DYNAMIC_INDEX,
};
pub use self::decoder::{Decoder, DecoderError, NeedMore, Representation};
pub use self::encoder::Encoder;
pub use self::header::{BytesStr, Header};
