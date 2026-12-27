use super::*;

fn active() -> (Session, Version) {
    let mut session = Session::default();
    let version = session.start(17).unwrap();
    session.ready(version).unwrap();
    (session, version)
}

#[test]
fn test_cua_only_one_private_owner_until_cleanup() {
    let mut session = Session::default();
    let first = session.start(17).unwrap();
    assert!(session.start(22).is_err());
    assert_eq!(session.owner, Some(17));
    assert!(session.begin_end(first.session_id));
    assert!(session.ready(first).is_err());
    assert!(session.start(22).is_err());
    session.finish_end();
    let second = session.start(22).unwrap();
    assert!(!session.begin_end(first.session_id));
    assert_ne!(first, second);
    assert_eq!(session.owner, Some(22));
}

#[test]
fn test_cua_correction_discards_late_search_and_duplicate_text() {
    let (mut session, first) = active();
    session.set_voice(first, true).unwrap();
    assert!(session.annotate(first, 1, Some(Mark::Search)));
    let corrected = session.interrupt(first).unwrap();
    assert_eq!(session.mark, None);
    assert!(session.interrupt(first).is_err());
    assert!(session.voice);
    assert!(session.annotate(corrected, 2, Some(Mark::Help)));
    let seq = session.seq;
    assert!(!session.annotate(first, 9, Some(Mark::Search)));
    assert!(!session.annotate(corrected, 2, None));
    assert!(!session.annotate(corrected, 1, None));
    assert_eq!(session.seq, seq);
    assert_eq!(session.mark, Some(Mark::Help));
}

#[test]
fn test_cua_voice_stop_keeps_session_and_clears_pending_marks() {
    let (mut session, version) = active();
    session.set_voice(version, true).unwrap();
    session.annotate(version, 1, Some(Mark::Three));
    session.set_voice(version, false).unwrap();
    assert!(!session.voice);
    assert_eq!(session.phase, Phase::Active);
    assert_eq!(session.mark, None);
    assert_eq!(session.version, version);
    assert!(session.annotate(version, 2, Some(Mark::Three)));
}

#[test]
fn test_cua_reconnect_never_replays_voice_or_actions() {
    let (mut session, first) = active();
    session.set_voice(first, true).unwrap();
    session.annotate(first, 1, Some(Mark::Three));
    session.disconnect(first).unwrap();
    assert!(session.interrupt(session.version).is_err());
    let second = session.reconnect(session.version).unwrap();
    assert_ne!(first.session_id, second.session_id);
    assert_eq!(first.scope_epoch, second.scope_epoch);
    session.ready(second).unwrap();
    assert!(!session.voice);
    assert_eq!(session.mark, None);
    assert!(!session.annotate(first, 3, Some(Mark::Three)));
}

#[test]
fn test_cua_switch_scope_invalidates_previous_connection() {
    let (mut session, first) = active();
    let next = session.change_source(first).unwrap();
    assert!(session.ready(first).is_err());
    assert!(next.scope_epoch > first.scope_epoch);
    session.ready(next).unwrap();
    assert!(!session.annotate(first, 1, Some(Mark::Search)));
}
