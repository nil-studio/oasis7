//! Publication-barrier child termination helper for durable incremental store tests.
use std::{
    io,
    path::Path,
    process::{Child, Command, ExitStatus},
    thread,
    time::{Duration, Instant},
};

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            if let Err(error) = self.0.kill() {
                eprintln!("isolated test child {} kill failed: {error}", self.0.id());
            }
            if let Err(error) = self.0.wait() {
                eprintln!("isolated test child {} reap failed: {error}", self.0.id());
            }
        }
    }
}

/// Kill and reap this exact child at an owned fresh filesystem barrier. A
/// premature exit or timeout is an error; cleanup also runs on assertion panic.
pub(crate) fn kill_at_marker(
    command: &mut Command,
    marker: &Path,
    budget: Duration,
) -> io::Result<ExitStatus> {
    let deadline = Instant::now() + budget;
    let mut child = OwnedChild(command.spawn()?);
    loop {
        if let Some(status) = child.0.try_wait()? {
            return Err(io::Error::other(format!(
                "child exited before publication barrier: {status}"
            )));
        }
        if marker.try_exists()? {
            child.0.kill()?;
            return child.0.wait();
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "publication barrier deadline expired",
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
}
