use super::*;

#[test]
fn test_cua_stable_scroll_prefix_is_consumed_once() {
    let mut stream = Utterance::default();
    assert_eq!(stream.update("往下翻一页", false), None);
    assert_eq!(stream.update("往下翻一页 然后", false), None);
    assert_eq!(stream.update("往下翻一页 然后", false).as_deref(), Some("往下翻一页"));
    assert_eq!(stream.update("往下翻一页然后", false), None);
    assert_eq!(stream.update("往下翻一页然后点帮助", true).as_deref(), Some("点帮助"));
    assert_eq!(stream.update("不要往下翻一页然后", false), None);
    assert_eq!(stream.update("不要往下翻一页然后", false), None);
}

#[test]
fn test_cua_silence_and_single_utterance() {
    let mut segment = Segment::default();
    let quiet = [0; FRAME_BYTES];
    let voice = [8; FRAME_BYTES];
    for _ in 0..300 {
        assert!(segment.push(&quiet).is_none());
    }
    for _ in 0..18 {
        assert!(segment.push(&voice).is_none());
    }
    for _ in 0..18 {
        assert!(segment.push(&quiet).is_none());
    }
    assert!(segment.push(&quiet).unwrap().unwrap().len() > 18 * FRAME_BYTES);
    for _ in 0..40 {
        assert!(segment.push(&quiet).is_none());
    }
}

#[test]
fn test_cua_never_submit_fragments_of_overlong_speech() {
    let mut segment = Segment::default();
    for _ in 0..1600 {
        assert!(segment.push(&[8; FRAME_BYTES]).is_none());
    }
    assert!(!segment.overflow);
    for _ in 0..18 {
        assert!(segment.push(&[0; FRAME_BYTES]).is_none());
    }
    assert_eq!(segment.push(&[0; FRAME_BYTES]).unwrap().unwrap().len(), 1619 * FRAME_BYTES);
    // Start with a recognized utterance, not a single noise frame.
    for _ in 0..4 {
        assert!(segment.push(&[8; FRAME_BYTES]).is_none());
    }
    segment.data.resize(PCM_BYTES, 0);
    assert!(segment.push(&[8; FRAME_BYTES]).is_none());
    assert!(segment.overflow && segment.data.is_empty());
    for _ in 0..18 {
        assert!(segment.push(&[0; FRAME_BYTES]).is_none());
    }
    assert!(segment.push(&[0; FRAME_BYTES]).unwrap().is_err());
    assert!(!segment.overflow && segment.data.is_empty());
}
