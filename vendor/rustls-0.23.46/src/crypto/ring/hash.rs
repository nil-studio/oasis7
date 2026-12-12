#![allow(clippy::duplicate_mod)]

use alloc::boxed::Box;
use core::sync::atomic::AtomicUsize;

use super::ring_like::digest;
use crate::crypto;
use crate::msgs::enums::HashAlgorithm;

pub(crate) static SHA256: Hash = Hash {
    digest: &digest::SHA256,
    algorithm: HashAlgorithm::SHA256,
    _address_identity: AtomicUsize::new(0),
};
pub(crate) static SHA384: Hash = Hash {
    digest: &digest::SHA384,
    algorithm: HashAlgorithm::SHA384,
    _address_identity: AtomicUsize::new(0),
};

pub(crate) struct Hash {
    digest: &'static digest::Algorithm,
    algorithm: HashAlgorithm,
    // A provider's identity is its static allocation, separate from
    // immutable promoted values with a matching byte representation.
    _address_identity: AtomicUsize,
}

impl crypto::hash::Hash for Hash {
    fn start(&self) -> Box<dyn crypto::hash::Context> {
        Box::new(Context(digest::Context::new(self.digest)))
    }

    fn hash(&self, bytes: &[u8]) -> crypto::hash::Output {
        let mut ctx = digest::Context::new(self.digest);
        ctx.update(bytes);
        convert(ctx.finish())
    }

    fn output_len(&self) -> usize {
        self.digest.output_len()
    }

    fn algorithm(&self) -> HashAlgorithm {
        self.algorithm
    }

    fn fips(&self) -> bool {
        super::fips()
    }
}

struct Context(digest::Context);

impl crypto::hash::Context for Context {
    fn fork_finish(&self) -> crypto::hash::Output {
        convert(self.0.clone().finish())
    }

    fn fork(&self) -> Box<dyn crypto::hash::Context> {
        Box::new(Self(self.0.clone()))
    }

    fn finish(self: Box<Self>) -> crypto::hash::Output {
        convert(self.0.finish())
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}

fn convert(val: digest::Digest) -> crypto::hash::Output {
    crypto::hash::Output::new(val.as_ref())
}
