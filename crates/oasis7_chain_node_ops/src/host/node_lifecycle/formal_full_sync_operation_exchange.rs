use super::super::operation_snapshot::MAX_REQUEST_BODY;
use super::super::operation_snapshot::MAX_WINDOW;
use super::super::operation_snapshot::Publication;
use super::*;

impl Ledger {
    /// Persist before changing loaded-world pins. Even an identical existing
    /// intent is not replay permission: its external effect may already exist.
    pub fn begin_publication(
        &mut self,
        permit: &AttemptPermit,
        cut: &serde_json::Value,
        roots_digest: &str,
    ) -> Result<(), String> {
        self.begin_publication_with_finished_at(permit, cut, roots_digest, Instant::now)
    }

    // The real caller publishes external pins immediately after this returns.
    // Freeze the original attempt deadline across the durable intent write.
    pub fn begin_publication_with_finished_at(
        &mut self,
        permit: &AttemptPermit,
        cut: &serde_json::Value,
        roots_digest: &str,
        finished_at: impl FnOnce() -> Instant,
    ) -> Result<(), String> {
        self.check_attempt(permit)?;
        if self.state.publication_journal_version != Some(1)
            || self.state.publication.is_some()
            || self.state.active_request.is_some()
            || self.state.reservation.is_some()
            || roots_digest.len() != 64
            || !roots_digest.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("operation_recovery_required: publication unavailable".into());
        }
        let target: serde_json::Value = serde_json::from_slice(
            self.state
                .verified_target_json
                .as_ref()
                .ok_or("publication has no selected target")?,
        )
        .map_err(|e| e.to_string())?;
        if target
            .as_array()
            .is_none_or(|parts| parts.len() != 2 || parts.first() != Some(cut))
        {
            return Err("publication differs from the original selected cut".into());
        }
        let mut next = self.state.clone();
        next.publication = Some(Publication {
            intent_digest: local_io::digest(&(cut, roots_digest))?,
            installation_input_digest: self
                .state
                .installation
                .as_ref()
                .map(|installation| {
                    local_io::digest(&(&installation.manifest, &installation.retained_cas_hashes))
                })
                .transpose()?,
            attempt_no: permit.number,
            completed: false,
        });
        self.save(next)?;
        if finished_at() >= permit.deadline {
            // An intent may now be durable while the original attempt has
            // expired. Never authorize the external pin CAS with late fsync.
            // Preserve unknown/pending state for explicit fenced recovery.
            self.poisoned = true;
            return Err(self.local_error(LocalBlocker::AttemptExpired, "attempt_expired"));
        }
        Ok(())
    }

    /// Only the same live attempt may record a positively acknowledged pin
    /// publication. Reopen never turns an unknown publication into success.
    pub fn complete_publication(
        &mut self,
        permit: &AttemptPermit,
        cut: &serde_json::Value,
        roots_digest: &str,
    ) -> Result<(), String> {
        self.check_attempt(permit)?;
        let mut next = self.state.clone();
        let publication = next
            .publication
            .as_mut()
            .ok_or("missing publication intent")?;
        if publication.completed
            || publication.attempt_no != permit.number
            || publication.intent_digest != local_io::digest(&(cut, roots_digest))?
        {
            return Err("publication completion differs from original intent".into());
        }
        publication.completed = true;
        self.save(next)
    }

    pub fn charge_proof(&mut self, permit: &AttemptPermit, bytes: u64) -> Result<(), String> {
        self.check_attempt(permit)?;
        // The original selected cut has entered publication; no later proof
        // progress may change the frozen operation, even while the CAS result
        // remains unknown.
        if self.state.publication.is_some() {
            return Err("operation_recovery_required: publication has already started".into());
        }
        if bytes == 0 || bytes > 4 * 1024 * 1024 {
            return Err("invalid canonical proof size".into());
        }
        let mut next = self.state.clone();
        next.proof_pages = next
            .proof_pages
            .checked_add(1)
            .ok_or("proof page overflow")?;
        next.proof_bytes = next
            .proof_bytes
            .checked_add(bytes)
            .ok_or("proof bytes overflow")?;
        if next.proof_pages > next.policy.max_proof_pages
            || next.proof_bytes > next.policy.max_proof_bytes
        {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: proof",
            ));
        }
        self.save(next)
    }

    pub fn charge_material(
        &mut self,
        permit: &AttemptPermit,
        digest: &str,
        bytes: u64,
    ) -> Result<(), String> {
        self.check_attempt(permit)?;
        // Both new and repeated material charges belong to the original
        // pre-publication synchronization phase, never its final CAS.
        if self.state.publication.is_some() {
            return Err("operation_recovery_required: publication has already started".into());
        }
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) || bytes == 0 {
            return Err("invalid verified material identity".into());
        }
        if let Some(old) = self.state.materials.get(digest) {
            return if *old == bytes {
                Ok(())
            } else {
                Err("material size changed for original digest".into())
            };
        }
        let mut next = self.state.clone();
        next.material_bytes = next
            .material_bytes
            .checked_add(bytes)
            .ok_or("material bytes overflow")?;
        if next.material_bytes > next.material_limit || next.materials.len() >= 65_536 {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: material",
            ));
        }
        next.materials.insert(digest.into(), bytes);
        self.save(next)
    }

    /// Called after encoding/preflight and immediately before connection I/O.
    pub fn begin_exchange(
        &mut self,
        permit: &AttemptPermit,
        tx_credit: u64,
        rx_credit: u64,
    ) -> Result<ExchangePermit, String> {
        self.begin_exchange_with_finished_at(permit, tx_credit, rx_credit, Instant::now)
    }

    // Inject only the post-persistence observation time in native regression.
    // Production uses Instant::now after the durable ledger write/readback.
    pub fn begin_exchange_with_finished_at(
        &mut self,
        permit: &AttemptPermit,
        tx_credit: u64,
        rx_credit: u64,
        finished_at: impl FnOnce() -> Instant,
    ) -> Result<ExchangePermit, String> {
        self.check_attempt(permit)?;
        let attempt_no = permit.number;
        // The original selected cut has entered the local publication CAS.
        // Even a pending/unknown publication must not start another HTTP
        // exchange: its external effect may already exist and its admission
        // boundary is no longer a read-only synchronization operation.
        if self.state.publication.is_some() && !self.repairing_installation {
            return Err("operation_recovery_required: publication has already started".into());
        }
        if self.state.active_request.is_some() || self.state.reservation.is_some() {
            return Err("operation_recovery_required: previous exchange has not ended".into());
        }
        if !(1..=4).contains(&attempt_no)
            || self.state.exchanges_started == self.state.policy.max_exchanges
            || self.state.charged()? == self.state.policy.max_encoded_io_bytes
        {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: exchanges",
            ));
        }
        if tx_credit > MAX_REQUEST_BODY
            || rx_credit > MAX_WINDOW
            || (tx_credit == 0 && rx_credit == 0)
        {
            return Err("invalid initial HTTP body credit".into());
        }
        let remaining = self
            .state
            .policy
            .max_encoded_io_bytes
            .checked_sub(self.state.charged()?)
            .ok_or("invalid charged body credit")?;
        let rx_available = remaining.checked_sub(tx_credit).ok_or_else(|| {
            self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: initial HTTP body credit",
            )
        })?;
        if rx_credit > 0 && rx_available == 0 {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: initial HTTP body credit",
            ));
        }
        let rx_credit = rx_credit.min(rx_available);
        let initial = tx_credit
            .checked_add(rx_credit)
            .ok_or("initial credit overflow")?;
        if self
            .state
            .charged()?
            .checked_add(initial)
            .ok_or("initial credit overflow")?
            > self.state.policy.max_encoded_io_bytes
        {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: initial HTTP body credit",
            ));
        }
        let mut next = self.state.clone();
        next.exchanges_started = next
            .exchanges_started
            .checked_add(1)
            .ok_or("exchange overflow")?;
        let seq = next.exchanges_started;
        let nonce = local_io::random_id()?;
        next.active_request = Some((attempt_no, seq));
        next.active_request_nonce = Some(nonce.clone());
        next.tx_credit = tx_credit;
        next.rx_credit = rx_credit;
        self.save(next)?;
        if finished_at() >= permit.deadline {
            // Admission is already durable, but no I/O permit escaped. Retain
            // the paid original request and require explicit fenced recovery.
            self.poisoned = true;
            return Err(self.local_error(LocalBlocker::AttemptExpired, "attempt_expired"));
        }
        if let Err(error) = self.check_attempt(permit) {
            // Cancellation may arrive while the original admission is being
            // persisted. Its credit stays paid, but no socket permit escapes.
            self.poisoned = true;
            return Err(error);
        }
        Ok(ExchangePermit {
            identity: self.state.identity.clone(),
            attempt_nonce: permit.nonce.clone(),
            attempt_no,
            request_seq: seq,
            nonce,
        })
    }

    pub fn body_window_limit(&self, direction: Direction, desired: usize) -> Result<usize, String> {
        let unused = self
            .state
            .policy
            .max_encoded_io_bytes
            .checked_sub(self.state.charged()?)
            .ok_or("invalid charged body credit")?;
        let credit = match direction {
            Direction::Tx => self.state.tx_credit,
            Direction::Rx => self.state.rx_credit,
        };
        let available = unused
            .checked_add(credit)
            .ok_or("body window credit overflow")?;
        let size = (desired as u64).min(MAX_WINDOW).min(available);
        if size == 0 {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: encoded body window",
            ));
        }
        Ok(size as usize)
    }

    pub fn reserve(
        &mut self,
        permit: &AttemptPermit,
        request: &ExchangePermit,
        direction: Direction,
        bytes: u64,
    ) -> Result<Reservation, String> {
        self.reserve_with_finished_at(permit, request, direction, bytes, Instant::now)
    }

    pub fn reserve_with_finished_at(
        &mut self,
        permit: &AttemptPermit,
        request: &ExchangePermit,
        direction: Direction,
        bytes: u64,
        finished_at: impl FnOnce() -> Instant,
    ) -> Result<Reservation, String> {
        self.check_attempt(permit)?;
        let attempt = permit.number;
        self.check_exchange(request)?;
        if self.state.active_request != Some((attempt, request.request_seq))
            || self.state.reservation.is_some()
        {
            return Err("operation_recovery_required: wrong or unresolved exchange".into());
        }
        if bytes == 0 || bytes > MAX_WINDOW {
            return Err("invalid body I/O window".into());
        }
        let available = match direction {
            Direction::Tx => self.state.tx_credit,
            Direction::Rx => self.state.rx_credit,
        };
        let additional = bytes.saturating_sub(available);
        if self
            .state
            .charged()?
            .checked_add(additional)
            .ok_or("body credit overflow")?
            > self.state.policy.max_encoded_io_bytes
        {
            return Err(self.local_error(
                LocalBlocker::BudgetExhausted,
                "operation_budget_exhausted: encoded body bytes",
            ));
        }
        let mut next = self.state.clone();
        match direction {
            Direction::Tx => next.tx_credit = next.tx_credit.saturating_sub(bytes),
            Direction::Rx => next.rx_credit = next.rx_credit.saturating_sub(bytes),
        };
        next.window_seq = next
            .window_seq
            .checked_add(1)
            .ok_or("window sequence overflow")?;
        let token = Reservation {
            identity: self.state.identity.clone(),
            nonce: local_io::random_id()?,
            attempt_no: attempt,
            request_seq: request.request_seq,
            request_nonce: request.nonce.clone(),
            window_seq: next.window_seq,
            direction,
            bytes,
        };
        next.reservation = Some(token.clone());
        self.save(next)?;
        if finished_at() >= permit.deadline {
            // The original reservation is not refunded on unknown or late
            // persistence; no token is returned to authorize transport I/O.
            self.poisoned = true;
            return Err(self.local_error(LocalBlocker::AttemptExpired, "attempt_expired"));
        }
        if let Err(error) = self.check_attempt(permit) {
            self.poisoned = true;
            return Err(error);
        }
        Ok(token)
    }

    /// `actual` must come from the matching controlled Write/Read return.
    /// Crash/unknown calls have no such return and must NOT call this method.
    pub fn settle(&mut self, token: &Reservation, actual: u64) -> Result<(), String> {
        if self.state.reservation.as_ref() != Some(token) || actual > token.bytes {
            return Err("operation_recovery_required: mismatched settlement".into());
        }
        let mut next = self.state.clone();
        let counter = match token.direction {
            Direction::Tx => &mut next.encoded_tx_actual,
            Direction::Rx => &mut next.encoded_rx_actual,
        };
        *counter = counter.checked_add(actual).ok_or("body counter overflow")?;
        next.reservation = None;
        self.save(next)
    }

    fn check_exchange(&self, request: &ExchangePermit) -> Result<(), String> {
        if request.identity != self.state.identity
            || self.state.active_attempt_nonce.as_ref() != Some(&request.attempt_nonce)
            || self.state.active_request != Some((request.attempt_no, request.request_seq))
            || self.state.active_request_nonce.as_ref() != Some(&request.nonce)
        {
            return Err("operation_recovery_required: stale exchange permit".into());
        }
        Ok(())
    }

    /// Only after the controlled socket/worker has actually terminated.
    /// Does not resolve an unknown byte reservation on a reopened handle.
    pub fn finish_exchange(
        &mut self,
        permit: &AttemptPermit,
        request: &ExchangePermit,
    ) -> Result<(), String> {
        self.check_exchange(request)?;
        if self.recovered
            || self.poisoned
            || permit.identity != self.state.identity
            || permit.number != self.state.attempts_used
            || self.state.active_attempt_nonce.as_ref() != Some(&permit.nonce)
            || self.state.active_request != Some((permit.number, request.request_seq))
            || self.state.reservation.is_some()
        {
            return Err(
                "operation_recovery_required: outstanding exchange or body reservation".into(),
            );
        }
        let mut next = self.state.clone();
        next.active_request = None;
        next.active_request_nonce = None;
        next.tx_credit = 0;
        next.rx_credit = 0;
        self.save(next)
    }
}
