//! Wall-clock epoch interruption watchdog thread and RAII call ticket guard.

use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

enum WatchdogCommand {
    Arm { ticket: u64, timeout: Duration },
    Disarm { ticket: u64 },
    Shutdown,
}

pub(crate) struct EpochWatchdogController {
    next_ticket: AtomicU64,
    command_tx: mpsc::Sender<WatchdogCommand>,
    join_handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl EpochWatchdogController {
    pub(crate) fn new(engine: wasmtime::Engine) -> Self {
        let (command_tx, command_rx) = mpsc::channel::<WatchdogCommand>();
        let join_handle = std::thread::spawn(move || {
            let mut armed: BTreeMap<u64, Instant> = BTreeMap::new();
            loop {
                match armed.values().min().copied() {
                    Some(deadline) => {
                        let timeout = deadline.saturating_duration_since(Instant::now());
                        match command_rx.recv_timeout(timeout) {
                            Ok(command) => match command {
                                WatchdogCommand::Arm { ticket, timeout } => {
                                    armed.insert(ticket, Instant::now() + timeout);
                                }
                                WatchdogCommand::Disarm {
                                    ticket: disarm_ticket,
                                } => {
                                    armed.remove(&disarm_ticket);
                                }
                                WatchdogCommand::Shutdown => break,
                            },
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                engine.increment_epoch();
                                let now = Instant::now();
                                armed.retain(|_, deadline| *deadline > now);
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    None => match command_rx.recv() {
                        Ok(WatchdogCommand::Arm { ticket, timeout }) => {
                            armed.insert(ticket, Instant::now() + timeout);
                        }
                        Ok(WatchdogCommand::Disarm { .. }) => {}
                        Ok(WatchdogCommand::Shutdown) | Err(_) => break,
                    },
                }
            }
        });
        Self {
            next_ticket: AtomicU64::new(1),
            command_tx,
            join_handle: Mutex::new(Some(join_handle)),
        }
    }

    pub(crate) fn arm(self: &Arc<Self>, timeout_ms: u64) -> EpochWatchdogGuard {
        let ticket = self.next_ticket.fetch_add(1, Ordering::Relaxed);
        let _ = self.command_tx.send(WatchdogCommand::Arm {
            ticket,
            timeout: Duration::from_millis(timeout_ms.max(1)),
        });
        EpochWatchdogGuard {
            controller: Arc::clone(self),
            ticket,
        }
    }
}

impl Drop for EpochWatchdogController {
    fn drop(&mut self) {
        let _ = self.command_tx.send(WatchdogCommand::Shutdown);
        if let Some(join_handle) = self
            .join_handle
            .lock()
            .expect("watchdog mutex poisoned")
            .take()
        {
            let _ = join_handle.join();
        }
    }
}

pub(crate) struct EpochWatchdogGuard {
    controller: Arc<EpochWatchdogController>,
    ticket: u64,
}

impl Drop for EpochWatchdogGuard {
    fn drop(&mut self) {
        let _ = self.command_tx().send(WatchdogCommand::Disarm {
            ticket: self.ticket,
        });
    }
}

impl EpochWatchdogGuard {
    fn command_tx(&self) -> &mpsc::Sender<WatchdogCommand> {
        &self.controller.command_tx
    }
}
