use super::*;

#[test]
fn test_cua_local_waits_for_both_clauses_before_dispatch() {
    assert_eq!(local_command("往下翻一页", false), None);
    for _ in 0..3 {
        assert_eq!(local_command("往下翻一页 然后", false), None);
    }
    assert_eq!(local_command("往下翻一页 然后 点帮助", true).as_deref(), Some("往下翻一页然后点帮助"));
    assert_eq!(local_command("   ", true), None);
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
    for _ in 1..END_SILENCE_FRAMES {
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
    for _ in 1..END_SILENCE_FRAMES {
        assert!(segment.push(&[0; FRAME_BYTES]).is_none());
    }
    assert_eq!(segment.push(&[0; FRAME_BYTES]).unwrap().unwrap().len(), (1600 + END_SILENCE_FRAMES) * FRAME_BYTES);
    // Start with a recognized utterance, not a single noise frame.
    for _ in 0..MIN_SPEECH_FRAMES {
        assert!(segment.push(&[8; FRAME_BYTES]).is_none());
    }
    segment.data.resize(PCM_BYTES, 0);
    assert!(segment.push(&[8; FRAME_BYTES]).is_none());
    assert!(segment.overflow && segment.data.is_empty());
    for _ in 1..END_SILENCE_FRAMES {
        assert!(segment.push(&[0; FRAME_BYTES]).is_none());
    }
    assert!(segment.push(&[0; FRAME_BYTES]).unwrap().is_err());
    assert!(!segment.overflow && segment.data.is_empty());
}

#[test]
fn test_cua_spectrum_uses_voice_frequency_and_ignores_silence() {
    assert_eq!(spectrum(&[0; FRAME_BYTES]), [0.0; 16]);
    for (frequency, expected) in [(150.0, 1), (2200.0, 12)] {
        let pcm: Vec<_> = (0..320).flat_map(|i| {
            let phase = std::f32::consts::TAU * frequency * i as f32 / 16000.0;
            ((phase.sin() * 1800.0) as i16).to_le_bytes()
        }).collect();
        let bands = spectrum(&pcm);
        assert!(bands[expected] > 0.6);
        assert!(bands.iter().enumerate().all(|(i, &v)| i == expected || v < 0.1));
    }
}

#[test]
fn test_cua_breath_keeps_both_clauses_in_one_transcription() {
    let mut segment = Segment::default();
    let mut clips = Vec::new();
    for (sample, frames) in [(8, 25), (0, 45), (12, 20), (0, 54)] {
        for _ in 0..frames {
            assert!(segment.push(&[sample; FRAME_BYTES]).is_none());
        }
    }
    for _ in 0..100 {
        if let Some(clip) = segment.push(&[0; FRAME_BYTES]) {
            clips.push(clip.unwrap());
        }
    }
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].len(), 145 * FRAME_BYTES);
    assert_eq!(clips[0][0], 8);
    assert_eq!(clips[0][70 * FRAME_BYTES], 12);
}

#[test]
fn test_cua_short_noise_does_not_start_or_replace_transcription() {
    let mut segment = Segment::default();
    for _ in 0..5 {
        assert!(segment.push(&[8; FRAME_BYTES]).is_none());
        assert!(segment.voiced < MIN_SPEECH_FRAMES);
    }
    for _ in 0..100 {
        assert!(segment.push(&[0; FRAME_BYTES]).is_none());
    }
    assert!(segment.data.len() <= (PRE_ROLL_FRAMES + 3) * FRAME_BYTES);
}
