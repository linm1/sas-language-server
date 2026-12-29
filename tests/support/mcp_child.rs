use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

pub fn finish(child: &mut Child) {
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(child.try_wait(), Ok(Some(_))) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}
