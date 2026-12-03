use std::{
    process::Child,
    time::{Duration, Instant},
};

pub(crate) struct Children(pub(crate) Vec<Child>);
impl Children {
    pub(crate) fn results(&mut self) -> Vec<i32> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let results: Option<Vec<_>> = self
                .0
                .iter_mut()
                .map(|child| {
                    child
                        .try_wait()
                        .unwrap()
                        .map(|status| status.code().unwrap_or(-1))
                })
                .collect();
            if let Some(results) = results {
                return results;
            }
            assert!(
                Instant::now() < deadline,
                "outbox children exceeded their deadline"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for Children {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let live: Vec<_> = self
                .0
                .iter_mut()
                .filter_map(|child| match child.try_wait() {
                    Ok(Some(_)) => None,
                    _ => Some(child.id()),
                })
                .collect();
            if live.is_empty() {
                break;
            }
            if Instant::now() >= deadline {
                eprintln!("outbox child cleanup failed: {live:?}");
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
