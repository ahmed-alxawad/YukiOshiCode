//! SSE decoding: the same bytes give the same payloads however they are split, a too-large
//! event fails, and decoding time grows in line with the input size.

use std::time::Instant;

use yukioshi_ai::http::sse::{SseDecoder, SseError, SseFilter, data_events};

fn sample() -> Vec<u8> {
    let mut text = String::new();
    for index in 0..200 {
        text.push_str(&format!(
            "event: item\r\ndata: {{\"index\":{index},\"text\":\"h\u{e9}llo \u{1f600}\"}}\r\n\r\n"
        ));
        text.push_str(&format!(": keepalive\n\ndata: part {index}\ndata: more\n\n"));
    }
    text.push_str("data: [DONE]\n\n");
    text.into_bytes()
}

fn filter() -> SseFilter {
    SseFilter { keep_done: false, events: None }
}

fn decode_in_pieces(bytes: &[u8], size: usize) -> Vec<String> {
    let mut decoder = SseDecoder::new(filter());
    let mut out = Vec::new();
    for piece in bytes.chunks(size) {
        decoder.feed(piece, &mut out).expect("feed");
    }
    out
}

#[test]
fn every_split_gives_the_same_payloads() {
    let bytes = sample();
    let whole = data_events(&bytes, &filter()).expect("whole");
    assert_eq!(whole.len(), 400, "200 items of two events each, [DONE] dropped");
    for size in [1, 2, 3, 5, 7, 16, 64, 1000] {
        assert_eq!(decode_in_pieces(&bytes, size), whole, "chunk size {size}");
    }
}

#[test]
fn a_split_inside_a_crlf_pair_or_a_utf8_character_is_handled() {
    let bytes = "data: a\r\n\r\ndata: \u{1f600}\n\n".as_bytes().to_vec();
    let expected = vec!["a".to_owned(), "\u{1f600}".to_owned()];
    for cut in 1..bytes.len() {
        let mut decoder = SseDecoder::new(filter());
        let mut out = Vec::new();
        decoder.feed(&bytes[..cut], &mut out).expect("first part");
        decoder.feed(&bytes[cut..], &mut out).expect("second part");
        assert_eq!(out, expected, "cut at {cut}");
    }
}

#[test]
fn an_event_over_the_limit_fails_closed() {
    let mut decoder = SseDecoder::new(filter()).with_max_event_bytes(16);
    let mut out = Vec::new();
    let error = decoder.feed(b"data: this line is longer than sixteen bytes\n\n", &mut out).err();
    assert!(matches!(error, Some(SseError::EventTooLarge(16))), "{error:?}");
}

#[test]
fn decoding_time_grows_linearly_with_input_size() {
    let small: Vec<u8> = sample().repeat(64);
    let large: Vec<u8> = sample().repeat(256);
    let timed = |bytes: &[u8]| {
        let started = Instant::now();
        let mut decoder = SseDecoder::new(filter());
        let mut out = Vec::new();
        for piece in bytes.chunks(4096) {
            decoder.feed(piece, &mut out).expect("feed");
        }
        (started.elapsed(), out.len())
    };
    let (first, _) = timed(&small);
    let (second, count) = timed(&large);
    let ratio = second.as_secs_f64() / first.as_secs_f64().max(1e-9);
    println!(
        "sse: {} bytes in {:?}; {} bytes in {:?}; {} events; ratio {:.2} (linear is 4.00)",
        small.len(),
        first,
        large.len(),
        second,
        count,
        ratio
    );
    assert_eq!(count, 400 * 256);
    assert!(ratio < 12.0, "quadratic-looking ratio {ratio:.2}");
}
