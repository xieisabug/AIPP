use super::*;
use std::collections::VecDeque;

#[test]
fn test_modelbest_resampling_fractional_and_bounded() {
    for rate in [44100, 48000, 16000, 8000] {
        let mut resampler = Downsample::default();
        let mut samples = VecDeque::new();
        for _ in 0..rate {
            resampler.push(0.25, rate, &mut samples);
        }
        assert_eq!(samples.len(), UNIT);
        assert!(samples.iter().all(|v| *v == 0.25));
        for _ in 0..rate {
            resampler.push(0., rate, &mut samples);
        }
        assert_eq!(samples.len(), UNIT);
        assert!(samples.iter().all(|v| *v == 0.));
    }
}

#[test]
fn test_modelbest_echo_reference_reduces_delayed_playback_but_keeps_user_voice() {
    // Deterministic uncorrelated sample streams, with a 70 ms playback delay.
    let mut seed = 1u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as f32 / u32::MAX as f32 - 0.5) * 0.8
    };
    let speaker: Vec<_> = (0..UNIT + 4800).map(|_| noise()).collect();
    let rendered = HistoryRing::new(RENDERED_CAP);
    for &s in &speaker {
        rendered.push(s);
    }
    let voice: Vec<_> = (0..UNIT).map(|_| noise() * 0.1).collect();
    let mut microphone = voice.clone();
    suppress_echo(&mut microphone, &rendered);
    assert_eq!(voice, microphone);
    for (sample, echo) in microphone.iter_mut().zip(&speaker[4800 - 1120..]) {
        *sample += 0.4 * echo;
    }
    let error = |a: &[f32]| a.iter().zip(&voice).map(|(x, y)| (x - y).powi(2)).sum::<f32>();
    let before = error(&microphone);
    suppress_echo(&mut microphone, &rendered);
    assert!(error(&microphone) < before * 0.02);
}

#[test]
fn test_modelbest_voice_cancellation_clears_input_and_queued_output() {
    let (audio, _failed, output) = Audio::fixture();
    audio.input.extend([0.5; 800]);
    assert!(audio.level() > 0.);
    audio.play(vec![0.2; 4 * OUTPUT_RATE]);
    assert_eq!(output.len(), 4 * OUTPUT_RATE);
    audio.discard_input();
    audio.stop_playing();
    assert_eq!(audio.level(), 0.);
    assert!(audio.take_unit().iter().all(|&sample| sample == 0.));
    assert!(output.is_empty());
}

#[test]
fn test_modelbest_plays_through_packet_jitter_and_drains_short_tail() {
    let mut playout = Playout::default();
    let mut queued = 1000;
    let mut played = 0;
    let delay = 1000 / 6;
    for ms in 0..(2000 + delay as i32) {
        if ms == 1120 {
            queued += 1000;
        }
        if playout.ready(queued == 0, 1000) {
            queued -= 1;
            played += 1;
        }
        assert_eq!(played, (ms + 1 - delay as i32).max(0));
    }
    assert!(!playout.ready(true, 1000));
    assert!((0..delay).all(|_| !playout.ready(false, 1000)));
    assert!(playout.ready(false, 1000));
}

#[test]
fn test_modelbest_carry_microphone_samples_over_unit_boundary() {
    let (audio, _, _) = Audio::fixture();
    audio.input.extend(vec![0.25; UNIT + 400]);
    assert_eq!(audio.take_unit(), vec![0.25; UNIT]);
    assert_eq!(&audio.take_unit()[..400], &[0.25; 400]);
}

#[test]
fn test_modelbest_i16_conversion_and_tail_hold() {
    assert!((i16_to_f32(16384) - 0.5).abs() < 1e-4);
    assert_eq!(f32_to_i16(0.5), 16384);
    assert_eq!(f32_to_u16(0.0), 32768);
    let (audio, _, _) = Audio::fixture();
    assert!(!audio.playing_or_tail());
    audio.last_sound_ms.store(audio.origin.elapsed().as_millis().max(1) as u64, Ordering::Relaxed);
    assert!(audio.playing_or_tail());
}
