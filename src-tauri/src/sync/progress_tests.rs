use super::*;

#[test]
fn test_transfer_progress_upload_counts_only_receipts() {
    let start = Instant::now();
    let mut meter = Meter::new(Phase::Preparing, 0, None, start);
    meter.next_batch(800, start);
    assert_eq!(meter.value.done, 0);
    meter.next_batch(300, start); // split or retry
    meter.acknowledge(3, start + Duration::from_secs(2));
    meter.next_batch(500, start + Duration::from_secs(3));
    let p = meter.snapshot(start + Duration::from_secs(4));
    assert_eq!((p.done, p.rows, p.batch_bytes), (300, 3, 500));
    assert_eq!((p.elapsed_ms, p.idle_ms), (4000, 1000));
}

#[test]
fn test_transfer_progress_resumes_without_double_counting_after_retry() {
    let start = Instant::now();
    let mut meter = Meter::new(Phase::DownloadParts, 400, Some(1600), start);
    assert!(!meter.advance(420, start + Duration::from_millis(20)));
    assert!(meter.advance(800, start + Duration::from_millis(300)));
    assert!(!meter.part_attempt(800, 1, start + Duration::from_millis(301)));
    meter.advance(1000, start + Duration::from_millis(500));
    assert!(meter.part_attempt(800, 2, start + Duration::from_millis(800)));
    assert_eq!((meter.value.done, meter.value.resumed, meter.value.attempt), (800, 400, 2));
    assert!(meter.advance(1600, start + Duration::from_secs(1)));
    let state = Progress(std::sync::Mutex::new(Some(meter)));
    assert_eq!(state.snapshot().unwrap().done, 1600);
    state.clear();
    assert!(state.snapshot().is_none());
}
