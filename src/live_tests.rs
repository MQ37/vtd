use super::*;

fn speech(seconds: usize) -> Vec<u8> {
    [0x00, 0x10].repeat(seconds * BYTES_PER_SECOND / 2)
}

#[test]
fn cuts_at_the_quietest_point_without_cutting_samples() {
    let mut pcm = speech(12);
    let pause = 11 * BYTES_PER_SECOND;
    pcm[pause - 3200..pause + 3200].fill(0);
    let cut = segment_cut(&pcm);
    assert!(cut.abs_diff(pause) <= 3200);
    assert_eq!(cut % 2, 0);
}

#[test]
fn previews_before_release_and_only_commits_the_final_decode() {
    let input = Input::default();
    input.append(&speech(2));
    let mut seen = Vec::new();
    let result = decode_live(&input, |_, final_segment| {
        Ok(if final_segment { "Claude Code" } else { "cloud code" }.to_owned())
    }, |_, draft| {
        seen.push(draft.to_string());
        input.finish();
    });
    assert_eq!(seen, ["cloud code"]);
    assert_eq!(result.unwrap(), "Claude Code");
}

#[test]
fn bounds_long_decodes_and_does_not_duplicate_committed_text() {
    let input = Input::default();
    input.append(&speech(30));
    input.finish();
    let mut decoded = 0;
    let mut count = 0;
    let result = decode_live(&input, |pcm, final_segment| {
        assert!(final_segment);
        assert!(pcm.len() <= 12 * BYTES_PER_SECOND);
        decoded += pcm.len();
        count += 1;
        Ok(count.to_string())
    }, |_, _| {}).unwrap();
    assert_eq!(decoded, 30 * BYTES_PER_SECOND);
    assert_eq!(result, "1 2 3");
}

#[test]
fn does_not_decode_digital_silence_or_accidental_taps() {
    for pcm in [vec![0; 14 * BYTES_PER_SECOND], speech(1)[..8192].to_vec()] {
        let input = Input::default();
        input.append(&pcm);
        input.finish();
        let result = decode_live(&input, |_, _| panic!("sent silence or a tap to ASR"), |_, _| {});
        assert_eq!(result.unwrap(), "");
    }
}

#[test]
fn partial_failure_does_not_discard_speech() {
    let input = Input::default();
    input.append(&speech(2));
    assert_eq!(decode_live(&input, |_, final_segment| {
        if final_segment { Ok("Apify".to_owned()) } else {
            input.finish();
            Err("preview failed".to_owned())
        }
    }, |_, _| panic!("published failed preview")).unwrap(), "Apify");
}
