//! Opt-in operator evidence only; never changes admission or execution authority.
use oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1;
use oasis7_runtime::World;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

static SUBSCRIBER_COUNT: AtomicUsize = AtomicUsize::new(0);
static NEXT_SUBSCRIBER_ID: AtomicU64 = AtomicU64::new(1);
static SUBSCRIBERS: Mutex<Vec<(u64, mpsc::Sender<serde_json::Value>)>> = Mutex::new(Vec::new());

fn env_diagnostic_enabled() -> bool {
    std::env::var("OASIS7_COGNITION_AUTHORITY_DIAGNOSTIC").as_deref() == Ok("1")
}

fn clock_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_micros()
        .min(u64::MAX as u128) as u64
}

pub fn timestamp() -> Option<u64> {
    if !env_diagnostic_enabled() && SUBSCRIBER_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    Some(clock_us())
}

pub fn context_digest_for_commitment(request_commitment: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7/operator-cognition-authority/v1\0");
    hasher.update(request_commitment.as_bytes());
    hasher.finalize().to_hex().to_string()
}

pub fn action_digest_for_correlation(
    correlation: &oasis7_world_service::RequestCorrelation,
) -> Option<String> {
    let bytes = serde_json::to_vec(correlation).ok()?;
    Some(action_digest_for_bytes(&bytes))
}

fn action_digest_for_bytes(bytes: &[u8]) -> String {
    let mut action = blake3::Hasher::new();
    action.update(b"oasis7/operator-cognition-action/v1\0");
    action.update(bytes);
    action.finalize().to_hex().to_string()
}

pub struct DiagnosticSubscription {
    id: u64,
    receiver: mpsc::Receiver<serde_json::Value>,
}

impl DiagnosticSubscription {
    pub fn drain_for_context_digest(&self, context_digest: &str) -> Vec<serde_json::Value> {
        let mut records = Vec::new();
        while let Ok(record) = self.receiver.try_recv() {
            if record["context_digest"].as_str() == Some(context_digest) {
                records.push(record);
            }
        }
        records
    }

    pub fn drain_all(&self) -> Vec<serde_json::Value> {
        let mut records = Vec::new();
        while let Ok(record) = self.receiver.try_recv() {
            records.push(record);
        }
        records
    }
}

impl Drop for DiagnosticSubscription {
    fn drop(&mut self) {
        let mut guard = SUBSCRIBERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = guard.len();
        guard.retain(|(id, _)| *id != self.id);
        let removed = before.saturating_sub(guard.len());
        if removed > 0 {
            SUBSCRIBER_COUNT.fetch_sub(removed, Ordering::Release);
        }
    }
}

pub fn subscribe() -> DiagnosticSubscription {
    let id = NEXT_SUBSCRIBER_ID.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = mpsc::channel();
    let mut guard = SUBSCRIBERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.push((id, sender));
    SUBSCRIBER_COUNT.fetch_add(1, Ordering::Release);
    drop(guard);
    DiagnosticSubscription { id, receiver }
}

fn notify_subscribers(value: &serde_json::Value) {
    if SUBSCRIBER_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut guard = SUBSCRIBERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let before = guard.len();
    guard.retain(|(_, sender)| sender.send(value.clone()).is_ok());
    let dropped = before.saturating_sub(guard.len());
    if dropped > 0 {
        SUBSCRIBER_COUNT.fetch_sub(dropped, Ordering::Release);
    }
}

pub fn publication_success(current_tick: u64) {
    let env_on = env_diagnostic_enabled();
    let sub_on = SUBSCRIBER_COUNT.load(Ordering::Acquire) > 0;
    if !env_on && !sub_on {
        return;
    }
    let elapsed_us = clock_us();
    let value = serde_json::json!({"stage":"publication_success", "producer_pid":std::process::id(),
        "elapsed_us":elapsed_us, "current_tick":current_tick});
    if sub_on {
        notify_subscribers(&value);
    }
    if env_on && let Some(sender) = writer() {
        let _ = enqueue(sender, format!("cognition_authority_diagnostic {value}"));
    }
}

pub fn observe(
    stage: &'static str,
    request_commitment: &str,
    captured: &RuntimeCognitionBaseBindingV1,
    world: &World,
    correlation: Option<&oasis7_world_service::RequestCorrelation>,
    pin_bracket: Option<(u64, u64)>,
) {
    let env_on = env_diagnostic_enabled();
    let sub_on = SUBSCRIBER_COUNT.load(Ordering::Acquire) > 0;
    if !env_on && !sub_on {
        return;
    }
    let elapsed_us = clock_us();
    let current_tick = world.state().time;
    let current_binding = world.current_cognition_base_binding().ok();
    let action_bytes = correlation.and_then(|value| serde_json::to_vec(value).ok());
    let mut value = evidence(
        stage,
        request_commitment,
        captured,
        current_tick,
        current_binding.as_ref(),
        action_bytes.as_deref(),
    );
    value["producer_pid"] = serde_json::json!(std::process::id());
    value["elapsed_us"] = serde_json::json!(elapsed_us);
    value["pin_begin_us"] = serde_json::json!(pin_bracket.map(|pair| pair.0));
    value["pin_end_us"] = serde_json::json!(pin_bracket.map(|pair| pair.1));
    if sub_on {
        notify_subscribers(&value);
    }
    if env_on && let Some(sender) = writer() {
        let _ = enqueue(sender, format!("cognition_authority_diagnostic {value}"));
    }
}

fn spawn_writer<W: std::io::Write + Send + 'static>(
    mut sink: W,
) -> Option<std::sync::mpsc::SyncSender<String>> {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<String>(16);
    // Never join: even a permanently blocked sink must not delay shutdown.
    std::thread::Builder::new()
        .name("cognition-diagnostic".into())
        .spawn(move || {
            for line in receiver {
                if writeln!(sink, "{line}").is_err() {
                    break;
                }
            }
        })
        .ok()
        .map(|_| sender)
}

fn writer() -> Option<&'static std::sync::mpsc::SyncSender<String>> {
    static WRITER: std::sync::OnceLock<Option<std::sync::mpsc::SyncSender<String>>> =
        std::sync::OnceLock::new();
    WRITER
        .get_or_init(|| {
            #[cfg(unix)]
            {
                use std::os::fd::AsFd;
                // Duplicate the fd without holding Rust's global stderr lock.
                let owned = std::io::stderr().as_fd().try_clone_to_owned().ok()?;
                spawn_writer(std::fs::File::from(owned))
            }
            #[cfg(not(unix))]
            {
                None
            }
        })
        .as_ref()
}

fn enqueue(sender: &std::sync::mpsc::SyncSender<String>, line: String) -> bool {
    sender.try_send(line).is_ok()
}

fn base_lineage_matches(
    captured: &RuntimeCognitionBaseBindingV1,
    current: &RuntimeCognitionBaseBindingV1,
) -> bool {
    !matches!(current.finality_status.as_str(), "reorged" | "suspended")
        && captured.world_id == current.world_id
        && captured.branch_id == current.branch_id
        && captured.finality_epoch == current.finality_epoch
        && captured.finality_block_hash == current.finality_block_hash
        && captured.finality_status == current.finality_status
        && captured.reorg_epoch == current.reorg_epoch
        && captured.runtime_manifest_hash == current.runtime_manifest_hash
}

fn evidence(
    stage: &str,
    request_commitment: &str,
    captured: &RuntimeCognitionBaseBindingV1,
    current_tick: u64,
    current_binding: Option<&RuntimeCognitionBaseBindingV1>,
    action_bytes: Option<&[u8]>,
) -> serde_json::Value {
    let base_hash_equal =
        current_binding.map(|current| captured.base_world_hash == current.base_world_hash);
    let base_lineage_equal = current_binding.map(|current| base_lineage_matches(captured, current));
    serde_json::json!({
        "stage": stage,
        "context_digest": context_digest_for_commitment(request_commitment),
        "action_digest": action_bytes.map(action_digest_for_bytes),
        "captured_tick": captured.base_tick,
        "current_tick": current_tick,
        "base_hash_equal": base_hash_equal,
        "base_lineage_equal": base_lineage_equal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evidence_links_stages_without_disclosing_authority_values() {
        let binding = RuntimeCognitionBaseBindingV1 {
            world_id: "private-world".into(),
            branch_id: "private-branch".into(),
            finality_epoch: 0,
            finality_block_hash: None,
            finality_status: "pending".into(),
            base_tick: 7,
            base_world_hash: "private-hash".into(),
            reorg_epoch: 0,
            runtime_manifest_hash: "private-manifest".into(),
        };
        let a = evidence("delivery", "private-request", &binding, 7, None, None);
        let b = evidence(
            "execution",
            "private-request",
            &binding,
            8,
            None,
            Some(b"nonce-and-payload"),
        );
        assert_eq!(a["context_digest"], b["context_digest"]);
        assert!(a["action_digest"].is_null());
        let admitted = evidence(
            "admission",
            "private-request",
            &binding,
            7,
            Some(&binding),
            Some(b"nonce-and-payload"),
        );
        let mut tick_advanced = binding.clone();
        tick_advanced.base_tick = 8;
        tick_advanced.base_world_hash = "private-next-hash".into();
        let advanced = evidence(
            "execution",
            "private-request",
            &binding,
            8,
            Some(&tick_advanced),
            Some(b"nonce-and-payload"),
        );
        let mut lineage_drifted = tick_advanced.clone();
        lineage_drifted.runtime_manifest_hash = "private-other-manifest".into();
        let drifted = evidence(
            "execution",
            "private-request",
            &binding,
            8,
            Some(&lineage_drifted),
            Some(b"same-nonce-different-payload"),
        );
        assert_eq!(admitted["action_digest"], b["action_digest"]);
        assert_ne!(drifted["action_digest"], b["action_digest"]);
        assert!(a["base_hash_equal"].is_null());
        assert!(a["base_lineage_equal"].is_null());
        assert_eq!(admitted["base_hash_equal"], serde_json::json!(true));
        assert_eq!(admitted["base_lineage_equal"], serde_json::json!(true));
        assert_eq!(advanced["base_hash_equal"], serde_json::json!(false));
        assert_eq!(advanced["base_lineage_equal"], serde_json::json!(true));
        assert_eq!(drifted["base_hash_equal"], serde_json::json!(false));
        assert_eq!(drifted["base_lineage_equal"], serde_json::json!(false));
        assert_eq!(b["current_tick"], 8);
        for sample in [&a, &b, &admitted, &advanced, &drifted] {
            assert!(!sample.to_string().contains("private"));
        }
    }

    #[test]
    fn blocked_writer_cannot_block_producer_and_failed_sink_disconnects() {
        struct BlockingSink {
            entered: std::sync::mpsc::SyncSender<()>,
            release: std::sync::mpsc::Receiver<()>,
        }
        impl std::io::Write for BlockingSink {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                let _ = self.entered.try_send(());
                let _ = self.release.recv();
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (entered, observed) = std::sync::mpsc::sync_channel(1);
        let (release, wait) = std::sync::mpsc::channel();
        let sender = spawn_writer(BlockingSink {
            entered,
            release: wait,
        })
        .unwrap();
        assert!(enqueue(&sender, "first".into()));
        observed
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (done, completion) = std::sync::mpsc::channel();
        let producer = sender.clone();
        std::thread::spawn(move || {
            let accepted = (0..64)
                .filter(|_| enqueue(&producer, "queued".into()))
                .count();
            done.send(accepted).unwrap();
        });
        // Release even on failure, so a failed regression leaves no blocked writer.
        let result = completion.recv_timeout(std::time::Duration::from_secs(2));
        release.send(()).unwrap();
        assert_eq!(result.unwrap(), 16);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut disconnected = false;
        while std::time::Instant::now() < deadline {
            if matches!(
                sender.try_send("after-close".into()),
                Err(std::sync::mpsc::TrySendError::Disconnected(_))
            ) {
                disconnected = true;
                break;
            }
            std::thread::yield_now();
        }
        assert!(disconnected, "failed sink must drop its receiver");
        assert!(!enqueue(&sender, "disconnected".into()));
    }
}
