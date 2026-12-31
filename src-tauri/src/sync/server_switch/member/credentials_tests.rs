use super::{Binding, Credential};
use std::sync::atomic::{AtomicUsize, Ordering};

fn profile() -> Binding {
    Binding {
        url: "https://example.test".into(),
        account: "first".into(),
        generation: "generation".into(),
        email: None,
        slot: "slot".into(),
    }
}

#[test]
fn test_member_credentials_merge_concurrent_reads() {
    let cache = Credential::new();
    let owner = profile();
    let reads = AtomicUsize::new(0);
    let barrier = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                barrier.wait();
                let result = cache.read(&owner, || {
                    reads.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    Ok(42)
                });
                assert_eq!(result, Ok(42));
            });
        }
    });
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}

#[test]
fn test_member_credentials_denial_requires_explicit_retry_and_success_is_reused() {
    let cache = Credential::new();
    let owner = profile();
    assert!(cache.read(&owner, || Err("denied".into())).is_err());
    assert!(cache.read(&owner, || panic!("background retry")).is_err());
    cache.retry_blocked();
    assert_eq!(cache.read(&owner, || Ok(1)), Ok(1));
    cache.retry_blocked();
    assert_eq!(cache.read(&owner, || panic!("already unlocked")), Ok(1));
    cache.replace(&owner, || Ok(2)).unwrap();
    assert_eq!(cache.read(&owner, || panic!("verified write")), Ok(2));
    assert!(cache.replace(&owner, || Err("verification failed".into())).is_err());
    assert!(cache.read(&owner, || panic!("failed write")).is_err());
    cache.forget();
    assert_eq!(cache.read(&owner, || Ok(3)), Ok(3));
}

#[test]
fn test_member_credentials_never_cross_binding_or_logout() {
    let owner = profile();
    for other in [
        Binding { slot: "other".into(), ..profile() },
        Binding { generation: "next".into(), ..profile() },
        Binding { account: "other".into(), ..profile() },
        Binding { url: "https://other.test".into(), ..profile() },
        Binding { email: Some("member@example.test".into()), ..profile() },
    ] {
        let cache = Credential::new();
        cache.replace(&owner, || Ok(1)).unwrap();
        assert_eq!(cache.read(&other, || Ok(2)), Ok(2));
        cache.forget();
        assert_eq!(cache.read(&other, || Ok(3)), Ok(3));
    }
}

#[test]
fn test_member_credentials_retry_during_prompt_does_not_discard_denial() {
    let cache = Credential::<usize>::new();
    let owner = profile();
    let result = cache.read(&owner, || {
        cache.retry_blocked();
        Err("denied".into())
    });
    assert!(result.is_err());
    assert!(cache.read(&owner, || panic!("second prompt")).is_err());
}
