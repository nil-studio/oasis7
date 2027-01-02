use alloc::boxed::Box;
use core::cmp::min;

use crate::crypto::cipher::{InboundOpaqueMessage, MessageDecrypter, MessageEncrypter};
use crate::error::Error;
use crate::log::trace;
use crate::msgs::message::{InboundPlainMessage, OutboundOpaqueMessage, OutboundPlainMessage};

#[cfg(all(feature = "ring", feature = "std"))]
pub(crate) use native_ring::NativeAllocationCredit;
#[cfg(all(feature = "ring", feature = "std"))]
use native_ring::RingRecordBacking;
#[cfg(all(feature = "ring", feature = "std"))]
pub use native_ring::{RingBackingError, RingServerAllocation};

#[cfg(all(feature = "ring", feature = "std"))]
mod native_ring {
    use alloc::boxed::Box;
    use core::alloc::Layout;

    use crate::crypto::ring::tls13::{Tls13MessageDecrypter, Tls13MessageEncrypter};
    use crate::sync::Arc;

    /// The sealed Ring profile could not attach its native record storage.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RingBackingError {
        /// The parent declined the exact allocation layout.
        Denied,
        /// An existing allocation belongs to another source.
        ForeignOwner,
        /// The record layer already holds live keys of a different kind.
        LiveKeys,
    }

    /// Exact allocation credits for the opt-in Ring server engine.
    ///
    /// The implementation holds each granted layout in the connection's parent
    /// account until Rustls releases its token. Rustls acquires credit before
    /// allocating its typed Box and releases it only after the Box is freed.
    pub trait RingServerAllocation: Send + Sync {
        /// Admit one actual Rustls allocation of `layout` and identify its credit.
        fn acquire(&self, layout: Layout) -> Result<usize, RingBackingError>;

        /// Return a previously granted credit. Rustls calls this once per grant,
        /// including during unwinding, so implementations must not panic.
        fn release(&self, token: usize);
    }

    pub(crate) struct NativeAllocationCredit {
        allocator: Arc<dyn RingServerAllocation>,
        token: usize,
    }

    impl NativeAllocationCredit {
        pub(crate) fn acquire(
            allocator: Arc<dyn RingServerAllocation>,
            layout: Layout,
        ) -> Result<Self, RingBackingError> {
            let token = allocator.acquire(layout)?;
            Ok(Self { allocator, token })
        }
    }

    impl Drop for NativeAllocationCredit {
        fn drop(&mut self) {
            self.allocator.release(self.token);
        }
    }

    pub(super) struct Slot<T> {
        // Field drop order releases the real storage before its parent credit.
        value: Option<Box<T>>,
        credit: NativeAllocationCredit,
    }

    impl<T> Slot<T> {
        fn new(allocator: Arc<dyn RingServerAllocation>) -> Result<Self, RingBackingError> {
            Ok(Self {
                value: None,
                credit: NativeAllocationCredit::acquire(allocator, Layout::new::<T>())?,
            })
        }

        pub(super) fn replace(&mut self, value: T) {
            match &mut self.value {
                Some(current) => **current = value,
                None => self.value = Some(Box::new(value)),
            }
        }

        pub(super) fn as_ref(&self) -> Option<&T> {
            self.value.as_deref()
        }

        pub(super) fn as_mut(&mut self) -> Option<&mut T> {
            self.value.as_deref_mut()
        }
    }

    pub(super) struct RingRecordBacking {
        pub(super) encrypter: Slot<Tls13MessageEncrypter>,
        pub(super) decrypter: Slot<Tls13MessageDecrypter>,
    }

    impl RingRecordBacking {
        pub(super) fn new(
            allocator: Arc<dyn RingServerAllocation>,
        ) -> Result<Self, RingBackingError> {
            Ok(Self {
                encrypter: Slot::new(allocator.clone())?,
                decrypter: Slot::new(allocator)?,
            })
        }

        pub(super) fn uses(&self, allocator: &Arc<dyn RingServerAllocation>) -> bool {
            Arc::ptr_eq(&self.encrypter.credit.allocator, allocator)
        }

        pub(super) fn acquire(
            &self,
            layout: Layout,
        ) -> Result<NativeAllocationCredit, RingBackingError> {
            NativeAllocationCredit::acquire(self.encrypter.credit.allocator.clone(), layout)
        }
    }
}

#[derive(PartialEq)]
enum DirectionState {
    /// No keying material.
    Invalid,

    /// Keying material present, but not yet in use.
    Prepared,

    /// Keying material in use.
    Active,
}

/// Record layer that tracks decryption and encryption keys.
pub(crate) struct RecordLayer {
    message_encrypter: Box<dyn MessageEncrypter>,
    message_decrypter: Box<dyn MessageDecrypter>,
    #[cfg(all(feature = "ring", feature = "std"))]
    ring_backing: Option<RingRecordBacking>,
    write_seq_max: u64,
    write_seq: u64,
    read_seq: u64,
    has_decrypted: bool,
    encrypt_state: DirectionState,
    decrypt_state: DirectionState,

    // Message encrypted with other keys may be encountered, so failures
    // should be swallowed by the caller.  This struct tracks the amount
    // of message size this is allowed for.
    trial_decryption_len: Option<usize>,
}

impl RecordLayer {
    /// Create new record layer with no keys.
    pub(crate) fn new() -> Self {
        Self {
            message_encrypter: <dyn MessageEncrypter>::invalid(),
            message_decrypter: <dyn MessageDecrypter>::invalid(),
            #[cfg(all(feature = "ring", feature = "std"))]
            ring_backing: None,
            write_seq_max: 0,
            write_seq: 0,
            read_seq: 0,
            has_decrypted: false,
            encrypt_state: DirectionState::Invalid,
            decrypt_state: DirectionState::Invalid,
            trial_decryption_len: None,
        }
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn admit_ring_keys(
        &mut self,
        allocator: crate::sync::Arc<dyn RingServerAllocation>,
    ) -> Result<(), RingBackingError> {
        if let Some(backing) = &self.ring_backing {
            if backing.uses(&allocator) {
                return Ok(());
            }
            return Err(RingBackingError::ForeignOwner);
        }
        // The sealed profile starts with invalid keys. Both allocations must
        // succeed before either is attached or any key is constructed.
        if self.encrypt_state != DirectionState::Invalid
            || self.decrypt_state != DirectionState::Invalid
        {
            return Err(RingBackingError::LiveKeys);
        }
        self.ring_backing = Some(RingRecordBacking::new(allocator)?);
        Ok(())
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn release_ring_keys(&mut self) {
        let backing = self.ring_backing.take();
        if backing.is_some() {
            self.encrypt_state = DirectionState::Invalid;
            self.decrypt_state = DirectionState::Invalid;
        }
        drop(backing);
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn acquire_native_state(
        &self,
        layout: core::alloc::Layout,
    ) -> Result<Option<NativeAllocationCredit>, RingBackingError> {
        self.ring_backing
            .as_ref()
            .map(|backing| backing.acquire(layout))
            .transpose()
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn has_ring_key_backing(&self) -> bool {
        self.ring_backing.is_some()
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn set_ring_encrypter(
        &mut self,
        cipher: crate::crypto::ring::tls13::Tls13MessageEncrypter,
        max_messages: u64,
    ) {
        self.ring_backing
            .as_mut()
            .unwrap()
            .encrypter
            .replace(cipher);
        self.reset_send_counter(max_messages);
        self.start_encrypting();
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn set_ring_decrypter(
        &mut self,
        cipher: crate::crypto::ring::tls13::Tls13MessageDecrypter,
        trial: Option<usize>,
    ) {
        self.ring_backing
            .as_mut()
            .unwrap()
            .decrypter
            .replace(cipher);
        self.read_seq = 0;
        self.decrypt_state = DirectionState::Prepared;
        self.start_decrypting();
        self.trial_decryption_len = trial;
    }

    fn encrypter(&mut self) -> &mut dyn MessageEncrypter {
        #[cfg(all(feature = "ring", feature = "std"))]
        if let Some(backing) = &mut self.ring_backing {
            return backing.encrypter.as_mut().expect("admitted Ring write key");
        }
        self.message_encrypter.as_mut()
    }

    fn decrypter(&mut self) -> &mut dyn MessageDecrypter {
        #[cfg(all(feature = "ring", feature = "std"))]
        if let Some(backing) = &mut self.ring_backing {
            return backing.decrypter.as_mut().expect("admitted Ring read key");
        }
        self.message_decrypter.as_mut()
    }

    /// Decrypt a TLS message.
    ///
    /// `encr` is a decoded message allegedly received from the peer.
    /// If it can be decrypted, its decryption is returned.  Otherwise,
    /// an error is returned.
    pub(crate) fn decrypt_incoming<'a>(
        &mut self,
        encr: InboundOpaqueMessage<'a>,
    ) -> Result<Option<Decrypted<'a>>, Error> {
        if self.decrypt_state != DirectionState::Active {
            return Ok(Some(Decrypted {
                want_close_before_decrypt: false,
                plaintext: encr.into_plain_message(),
            }));
        }

        // Set to `true` if the peer appears to getting close to encrypting
        // too many messages with this key.
        //
        // Perhaps if we send an alert well before their counter wraps, a
        // buggy peer won't make a terrible mistake here?
        //
        // Note that there's no reason to refuse to decrypt: the security
        // failure has already happened.
        let want_close_before_decrypt = self.read_seq == SEQ_SOFT_LIMIT;

        let encrypted_len = encr.payload.len();
        let seq = self.read_seq;
        match self.decrypter().decrypt(encr, seq) {
            Ok(plaintext) => {
                self.read_seq += 1;
                if !self.has_decrypted {
                    self.has_decrypted = true;
                }
                Ok(Some(Decrypted {
                    want_close_before_decrypt,
                    plaintext,
                }))
            }
            Err(Error::DecryptError) if self.doing_trial_decryption(encrypted_len) => {
                trace!("Dropping undecryptable message after aborted early_data");
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Encrypt a TLS message.
    ///
    /// `plain` is a TLS message we'd like to send.  This function
    /// panics if the requisite keying material hasn't been established yet.
    pub(crate) fn encrypt_outgoing(
        &mut self,
        plain: OutboundPlainMessage<'_>,
    ) -> OutboundOpaqueMessage {
        let seq = self.take_write_sequence();
        self.encrypter().encrypt(plain, seq).unwrap()
    }

    pub(crate) fn encrypt_outgoing_to(
        &mut self,
        plain: OutboundPlainMessage<'_>,
        output: &mut [u8],
    ) -> usize {
        let seq = self.take_write_sequence();
        self.encrypter().encrypt_to(plain, seq, output).unwrap()
    }

    #[cfg(all(feature = "ring", feature = "std"))]
    pub(crate) fn encrypt_outgoing_in_place(
        &mut self,
        typ: crate::ContentType,
        plain_len: usize,
        record: &mut [u8],
    ) -> Result<usize, Error> {
        let seq = self.take_write_sequence();
        self.encrypter()
            .encrypt_in_place(typ, plain_len, seq, record)
    }

    fn take_write_sequence(&mut self) -> u64 {
        debug_assert!(self.encrypt_state == DirectionState::Active);
        assert!(self.next_pre_encrypt_action() != PreEncryptAction::Refuse);
        let seq = self.write_seq;
        self.write_seq += 1;
        seq
    }

    /// Prepare to use the given `MessageEncrypter` for future message encryption.
    /// It is not used until you call `start_encrypting`.
    pub(crate) fn prepare_message_encrypter(
        &mut self,
        cipher: Box<dyn MessageEncrypter>,
        max_messages: u64,
    ) {
        self.message_encrypter = cipher;
        self.reset_send_counter(max_messages);
    }

    fn reset_send_counter(&mut self, max_messages: u64) {
        self.write_seq = 0;
        self.write_seq_max = min(SEQ_SOFT_LIMIT, max_messages);
        self.encrypt_state = DirectionState::Prepared;
    }

    /// Prepare to use the given `MessageDecrypter` for future message decryption.
    /// It is not used until you call `start_decrypting`.
    pub(crate) fn prepare_message_decrypter(&mut self, cipher: Box<dyn MessageDecrypter>) {
        self.message_decrypter = cipher;
        self.read_seq = 0;
        self.decrypt_state = DirectionState::Prepared;
    }

    /// Start using the `MessageEncrypter` previously provided to the previous
    /// call to `prepare_message_encrypter`.
    pub(crate) fn start_encrypting(&mut self) {
        debug_assert!(self.encrypt_state == DirectionState::Prepared);
        self.encrypt_state = DirectionState::Active;
    }

    /// Start using the `MessageDecrypter` previously provided to the previous
    /// call to `prepare_message_decrypter`.
    pub(crate) fn start_decrypting(&mut self) {
        debug_assert!(self.decrypt_state == DirectionState::Prepared);
        self.decrypt_state = DirectionState::Active;
    }

    /// Set and start using the given `MessageEncrypter` for future outgoing
    /// message encryption.
    pub(crate) fn set_message_encrypter(
        &mut self,
        cipher: Box<dyn MessageEncrypter>,
        max_messages: u64,
    ) {
        self.prepare_message_encrypter(cipher, max_messages);
        self.start_encrypting();
    }

    /// Set and start using the given `MessageDecrypter` for future incoming
    /// message decryption.
    pub(crate) fn set_message_decrypter(&mut self, cipher: Box<dyn MessageDecrypter>) {
        self.prepare_message_decrypter(cipher);
        self.start_decrypting();
        self.trial_decryption_len = None;
    }

    /// Set and start using the given `MessageDecrypter` for future incoming
    /// message decryption, and enable "trial decryption" mode for when TLS1.3
    /// 0-RTT is attempted but rejected by the server.
    pub(crate) fn set_message_decrypter_with_trial_decryption(
        &mut self,
        cipher: Box<dyn MessageDecrypter>,
        max_length: usize,
    ) {
        self.prepare_message_decrypter(cipher);
        self.start_decrypting();
        self.trial_decryption_len = Some(max_length);
    }

    pub(crate) fn finish_trial_decryption(&mut self) {
        self.trial_decryption_len = None;
    }

    pub(crate) fn next_pre_encrypt_action(&self) -> PreEncryptAction {
        self.pre_encrypt_action(0)
    }

    /// Return a remedial action when we are near to encrypting too many messages.
    ///
    /// `add` is added to the current sequence number.  `add` as `0` means
    /// "the next message processed by `encrypt_outgoing`"
    pub(crate) fn pre_encrypt_action(&self, add: u64) -> PreEncryptAction {
        match self.write_seq.saturating_add(add) {
            SEQ_HARD_LIMIT.. => PreEncryptAction::Refuse,
            v if v >= self.write_seq_max => PreEncryptAction::RefreshOrClose,
            _ => PreEncryptAction::Nothing,
        }
    }

    pub(crate) fn is_encrypting(&self) -> bool {
        self.encrypt_state == DirectionState::Active
    }

    /// Return true if we have ever decrypted a message. This is used in place
    /// of checking the read_seq since that will be reset on key updates.
    pub(crate) fn has_decrypted(&self) -> bool {
        self.has_decrypted
    }

    pub(crate) fn write_seq(&self) -> u64 {
        self.write_seq
    }

    pub(crate) fn read_seq(&self) -> u64 {
        self.read_seq
    }

    pub(crate) fn encrypted_len(&self, payload_len: usize) -> usize {
        #[cfg(all(feature = "ring", feature = "std"))]
        if let Some(backing) = &self.ring_backing {
            return backing
                .encrypter
                .as_ref()
                .expect("admitted Ring write key")
                .encrypted_payload_len(payload_len);
        }
        self.message_encrypter.encrypted_payload_len(payload_len)
    }

    fn doing_trial_decryption(&mut self, requested: usize) -> bool {
        match self
            .trial_decryption_len
            .and_then(|value| value.checked_sub(requested))
        {
            Some(remaining) => {
                self.trial_decryption_len = Some(remaining);
                true
            }
            _ => false,
        }
    }
}

/// Result of decryption.
#[derive(Debug)]
pub(crate) struct Decrypted<'a> {
    /// Whether the peer appears to be getting close to encrypting too many messages with this key.
    pub(crate) want_close_before_decrypt: bool,
    /// The decrypted message.
    pub(crate) plaintext: InboundPlainMessage<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PreEncryptAction {
    /// No action is needed before calling `encrypt_outgoing`
    Nothing,

    /// A `key_update` request should be sent ASAP.
    ///
    /// If that is not possible (for example, the connection is TLS1.2), a `close_notify`
    /// alert should be sent instead.
    RefreshOrClose,

    /// Do not call `encrypt_outgoing` further, it will panic rather than
    /// over-use the key.
    Refuse,
}

const SEQ_SOFT_LIMIT: u64 = 0xffff_ffff_ffff_0000u64;
const SEQ_HARD_LIMIT: u64 = 0xffff_ffff_ffff_fffeu64;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_encrypt_action_checks_limits() {
        let action = |write_seq_max, write_seq, add| {
            let mut record_layer = RecordLayer::new();
            record_layer.write_seq_max = write_seq_max;
            record_layer.write_seq = write_seq;
            record_layer.pre_encrypt_action(add)
        };

        assert_eq!(action(10, 8, 1), PreEncryptAction::Nothing);
        assert_eq!(action(10, 8, 2), PreEncryptAction::RefreshOrClose);
        assert_eq!(action(10, 11, 0), PreEncryptAction::RefreshOrClose);
        assert_eq!(
            action(SEQ_SOFT_LIMIT, SEQ_HARD_LIMIT - 1, 0),
            PreEncryptAction::RefreshOrClose
        );
        assert_eq!(
            action(SEQ_SOFT_LIMIT, SEQ_HARD_LIMIT - 1, 1),
            PreEncryptAction::Refuse
        );
    }

    #[test]
    fn test_has_decrypted() {
        use crate::{ContentType, ProtocolVersion};

        struct PassThroughDecrypter;
        impl MessageDecrypter for PassThroughDecrypter {
            fn decrypt<'a>(
                &mut self,
                m: InboundOpaqueMessage<'a>,
                _: u64,
            ) -> Result<InboundPlainMessage<'a>, Error> {
                Ok(m.into_plain_message())
            }
        }

        // A record layer starts out invalid, having never decrypted.
        let mut record_layer = RecordLayer::new();
        assert!(matches!(
            record_layer.decrypt_state,
            DirectionState::Invalid
        ));
        assert_eq!(record_layer.read_seq, 0);
        assert!(!record_layer.has_decrypted());

        // Preparing the record layer should update the decrypt state, but shouldn't affect whether it
        // has decrypted.
        record_layer.prepare_message_decrypter(Box::new(PassThroughDecrypter));
        assert!(matches!(
            record_layer.decrypt_state,
            DirectionState::Prepared
        ));
        assert_eq!(record_layer.read_seq, 0);
        assert!(!record_layer.has_decrypted());

        // Starting decryption should update the decrypt state, but not affect whether it has decrypted.
        record_layer.start_decrypting();
        assert!(matches!(record_layer.decrypt_state, DirectionState::Active));
        assert_eq!(record_layer.read_seq, 0);
        assert!(!record_layer.has_decrypted());

        // Decrypting a message should update the read_seq and track that we have now performed
        // a decryption.
        record_layer
            .decrypt_incoming(InboundOpaqueMessage::new(
                ContentType::Handshake,
                ProtocolVersion::TLSv1_2,
                &mut [0xC0, 0xFF, 0xEE],
            ))
            .unwrap();
        assert!(matches!(record_layer.decrypt_state, DirectionState::Active));
        assert_eq!(record_layer.read_seq, 1);
        assert!(record_layer.has_decrypted());

        // Resetting the record layer message decrypter (as if a key update occurred) should reset
        // the read_seq number, but not our knowledge of whether we have decrypted previously.
        record_layer.set_message_decrypter(Box::new(PassThroughDecrypter));
        assert!(matches!(record_layer.decrypt_state, DirectionState::Active));
        assert_eq!(record_layer.read_seq, 0);
        assert!(record_layer.has_decrypted());
    }
}
