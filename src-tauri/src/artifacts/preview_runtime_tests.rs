use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct FakeProcess {
    stopped: Arc<AtomicUsize>,
    exited: bool,
}

impl PreviewProcess for FakeProcess {
    fn running(&mut self) -> Result<bool, String> { Ok(!self.exited) }

    fn stop(&mut self) -> Result<(), String> {
        self.stopped.fetch_add(1, Ordering::SeqCst);
        self.exited = true;
        Ok(())
    }
}

#[test]
fn test_preview_close_targets_only_owned_instance_and_is_idempotent() {
    let servers = Servers::default();
    let first = FakeProcess::default();
    let stops = first.stopped.clone();
    let old = servers.begin("react").unwrap();
    servers.attach(&old, first).unwrap();
    let other = servers.begin("react-sidebar").unwrap();
    servers.attach(&other, FakeProcess::default()).unwrap();
    let new = servers.begin("react").unwrap();
    servers.attach(&new, FakeProcess::default()).unwrap();
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert!(!servers.running(&old).unwrap());
    servers.close_if_current(&old).unwrap();
    assert!(servers.running(&new).unwrap());
    servers.close("react").unwrap();
    servers.close("react").unwrap();
    assert!(!servers.running(&new).unwrap());
    assert!(servers.running(&other).unwrap());
}

#[test]
fn test_preview_late_install_cannot_replace_newer_instance() {
    let servers = Servers::default();
    let old = servers.begin("vue").unwrap();
    let current = servers.begin("vue").unwrap();
    servers.attach(&current, FakeProcess::default()).unwrap();
    let late = FakeProcess::default();
    let stops = late.stopped.clone();
    assert!(servers.attach(&old, late).is_err());
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert!(servers.running(&current).unwrap());
}

#[tokio::test]
async fn test_preview_ready_checks_exit_timeout_and_superseded_requests() {
    let servers = Servers::default();
    let request = servers.begin("preview").unwrap();
    servers.attach(&request, FakeProcess { exited: true, ..Default::default() }).unwrap();
    assert!(servers.wait_ready(&request, Duration::ZERO, || std::future::ready(true)).await.is_err());
    let request = servers.begin("preview").unwrap();
    let process = FakeProcess::default();
    let stops = process.stopped.clone();
    servers.attach(&request, process).unwrap();
    assert!(servers.wait_ready(&request, Duration::ZERO, || std::future::ready(false)).await.is_err());
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    let request = servers.begin("preview").unwrap();
    servers.attach(&request, FakeProcess::default()).unwrap();
    let mut probes = 0;
    servers.wait_ready(&request, Duration::from_secs(2), || {
        probes += 1;
        std::future::ready(probes == 2)
    }).await.unwrap();
    assert!(servers.running(&request).unwrap());
    servers.close("preview").unwrap();
    assert!(servers.wait_ready(&request, Duration::ZERO, || std::future::ready(true)).await.is_err());
}

#[test]
fn test_preview_reserves_distinct_ports_until_startup_finishes() {
    let first = PortReservation::reserve(41000..41003, |port| port != 41000).unwrap();
    let second = PortReservation::reserve(41000..41003, |port| port != 41000).unwrap();
    assert_eq!((first.0, second.0), (41001, 41002));
    assert!(PortReservation::reserve(41001..41003, |_| true).is_err());
    drop(first);
    assert_eq!(PortReservation::reserve(41001..41003, |_| true).unwrap().0, 41001);
}
