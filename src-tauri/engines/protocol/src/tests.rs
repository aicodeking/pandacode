use crate::{framing, profiler as p, speech as s};
use std::{io::ErrorKind, path::Path};

#[test]
fn frame_limit_includes_the_entire_body_but_not_the_prefix() {
    let frame = framing::encode(3, |out| out.write_all(b"abc")).unwrap();
    assert_eq!(frame, b"\x03\0\0\0abc");
    let mut input = frame.as_slice();
    assert_eq!(framing::read_frame(&mut input, 3).unwrap().unwrap(), b"abc");
    assert!(framing::read_frame(&mut input, 3).unwrap().is_none());
    assert_eq!(
        framing::read_frame(&mut frame.as_slice(), 2)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    let err = framing::encode(3, |out| {
        out.write_all(b"abc")?;
        out.write_all(b"x")
    })
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert!(framing::encode(1, |_| Ok(())).is_err());
}

#[test]
fn clean_eof_and_every_truncated_prefix_and_body_are_distinct() {
    let frame = framing::encode(8, |out| out.write_all(b"12345678")).unwrap();
    assert!(framing::read_frame(&mut &frame[..0], 8).unwrap().is_none());
    for i in 1..frame.len() {
        assert_eq!(
            framing::read_frame(&mut &frame[..i], 8).unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    }
}

#[test]
fn rejects_oversize_lengths_before_reading_the_body() {
    assert_eq!(s::MAX_FRAME, 64 * 1024 * 1024);
    for len in [0, s::MAX_FRAME as u32 + 1, u32::MAX] {
        assert_eq!(
            s::read_frame(&mut &len.to_le_bytes()[..])
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
    let mut bytes = (p::MAX_FRAME as u32 + 1).to_le_bytes();
    assert_eq!(
        p::read_request(&mut bytes.as_slice()).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    bytes = u32::MAX.to_le_bytes();
    assert!(framing::read_frame(&mut bytes.as_slice(), usize::MAX).is_err());
    let request = p::Request::TokenIds {
        text: "\n".repeat(p::MAX_FRAME / 2),
    };
    assert!(request.encode().is_err(), "count escaped JSON bytes");
}

#[test]
fn speech_matches_the_original_wire_bytes() {
    let load = s::LoadRequest {
        path: "m".into(),
        backend: s::Backend::Auto,
    };
    let bytes = s::encode(s::KIND_LOAD, &load, &[]).unwrap();
    assert_eq!(&bytes[4..], b"\x01{\"path\":\"m\",\"backend\":\"auto\"}\n");
    let request = s::TranscribeRequest {
        language: Some("en".into()),
        task: Some("translate".into()),
        vad_path: Some("a\nb".into()),
        filter_silence: true,
        chunk_samples: Some(16000),
        seconds_per30s: Some(1.2),
    };
    let bytes = s::encode(s::KIND_TRANSCRIBE, &request, &[0.5, -1.0]).unwrap();
    let frame = s::read_frame(&mut bytes.as_slice()).unwrap().unwrap();
    assert_eq!(frame.kind, 2);
    assert_eq!(frame.header, br#"{"language":"en","task":"translate","vadPath":"a\nb","filterSilence":true,"chunkSamples":16000}"#);
    assert_eq!(frame.pcm, [0.5, -1.0]);
    assert_eq!(&bytes[bytes.len() - 8..], &[0, 0, 0, 63, 0, 0, 128, 191]);
    let parsed: s::TranscribeRequest = frame.parse().unwrap();
    assert_eq!(parsed.vad_path, request.vad_path);
    assert_eq!(parsed.seconds_per30s, None);
}

#[test]
fn speech_rejects_misalignment_bad_json_and_unbounded_preamble() {
    for body in [b"x".as_slice(), b"\x02{}", b"\x02{}\n\x01\x02"] {
        let bytes = framing::encode(64, |out| out.write_all(body)).unwrap();
        assert!(s::read_frame(&mut bytes.as_slice()).is_err());
    }
    let mut data = vec![0; 64 * 1024];
    data.extend(s::HELLO);
    s::skip_to_hello(&mut data.as_slice()).unwrap();
    data.insert(0, 0);
    assert!(s::skip_to_hello(&mut data.as_slice()).is_err());

    let bytes = framing::encode(8, |out| out.write_all(b"\x01{\n")).unwrap();
    let mut output = Vec::new();
    s::serve(bytes.as_slice(), &mut output, &mut s::Echo).unwrap();
    let mut input = output.as_slice();
    s::skip_to_hello(&mut input).unwrap();
    let frame = s::read_frame(&mut input).unwrap().unwrap();
    assert_eq!(frame.kind, s::KIND_ERR);
    assert!(!frame.parse::<s::ErrorReply>().unwrap().message.is_empty());
}

#[test]
fn speech_serves_in_order_and_stops_at_shutdown() {
    let mut bytes = s::encode(
        s::KIND_LOAD,
        &s::LoadRequest {
            path: "m".into(),
            backend: s::Backend::Cpu,
        },
        &[],
    )
    .unwrap();
    bytes.extend(
        s::encode(
            s::KIND_TRANSCRIBE,
            &s::TranscribeRequest::default(),
            &[0.0; 3],
        )
        .unwrap(),
    );
    for kind in [s::KIND_RESET, 9, s::KIND_SHUTDOWN, s::KIND_RESET] {
        bytes.extend(s::encode(kind, &serde_json::json!({}), &[]).unwrap());
    }
    let mut output = Vec::new();
    s::serve(bytes.as_slice(), &mut output, &mut s::Echo).unwrap();
    let mut input = output.strip_prefix(b"PCSPEECH").unwrap();
    let mut next = || s::read_frame(&mut input).unwrap().unwrap();
    let loaded = next();
    assert_eq!(loaded.kind, 0x81);
    assert!(loaded
        .parse::<s::Loaded>()
        .unwrap()
        .backend
        .starts_with("echo-cpu"));
    let text = next();
    assert_eq!(text.kind, 0x82);
    assert_eq!(text.header, br#"{"text":"3 samples"}"#);
    assert_eq!(next().header, br#"{"text":""}"#);
    assert_eq!(next().kind, 0x83);
    assert!(input.is_empty());
}

#[test]
fn gpu_failure_retries_once_except_for_cancellation() {
    use s::{Backend, Failure};
    for fail in [
        Failure::TimedOut,
        Failure::Died,
        Failure::Engine("GPU init failed".into()),
        Failure::Cancelled,
    ] {
        let cancelled = fail == Failure::Cancelled;
        let mut first = Some(fail);
        let mut attempts = Vec::new();
        let result = s::load_with_fallback(|backend| {
            attempts.push(backend);
            first.take().map_or(Ok(backend), Err)
        });
        if cancelled {
            assert_eq!(attempts, [Backend::Auto]);
            assert_eq!(result, Err(Failure::Cancelled));
        } else {
            assert_eq!(attempts, [Backend::Auto, Backend::Cpu]);
            assert_eq!(result, Ok(Backend::Cpu));
        }
    }
    assert_eq!(s::load_with_fallback(Ok), Ok(Backend::Auto));
    assert_eq!(s::CPU_ONLY_ENV, ("TRANSCRIBE_BACKENDS", "cpu"));
}

fn load() -> p::Request {
    p::Request::Load {
        model_path: "model".into(),
        tokenizer_path: "tokenizer".into(),
    }
}

fn predict(text: &str) -> p::Profile {
    p::Profile {
        category: [1.0 / 13.0; 13],
        difficulty: [0.1; 10],
        skills: [[1.0 / 11.0; 11]; 10],
        flags: [0.12345678901234568; 7],
        checklist: [0.25; 24],
        out_p50: text.len() as f64,
    }
}

struct Fake;
impl p::Profiler for Fake {
    fn load(path: &Path, _: &Path) -> Result<Self, p::ErrorReply> {
        if path == Path::new("model") {
            Ok(Self)
        } else {
            Err(p::ErrorReply::corrupt("bad hash"))
        }
    }
    fn profile(&mut self, text: &str) -> Result<p::Profile, p::ErrorReply> {
        if text == "fail" {
            Err(p::ErrorReply::engine("runtime failed"))
        } else {
            Ok(predict(text))
        }
    }
    fn token_ids(&self, text: &str) -> Result<Vec<u32>, p::ErrorReply> {
        Ok(text.chars().map(u32::from).collect())
    }
}

fn serve(requests: &[p::Request]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for request in requests {
        let frame = request.encode().unwrap();
        let parsed = p::read_request(&mut frame.as_slice()).unwrap().unwrap();
        assert_eq!(request, &parsed);
        bytes.extend(frame);
    }
    let mut output = Vec::new();
    p::serve::<Fake>(bytes.as_slice(), &mut output).unwrap();
    output
}

#[test]
fn profiler_round_trips_all_operations_and_keeps_exact_doubles_in_order() {
    let requests = [
        load(),
        p::Request::Profile {
            texts: vec!["x".into(), "longer".into()],
        },
        p::Request::TokenIds {
            text: "a🐼".into()
        },
        p::Request::Profile { texts: vec![] },
        p::Request::Shutdown,
        load(),
    ];
    let output = serve(&requests);
    assert_eq!(p::PROFILE_WIDTH, 165);
    assert!(output.starts_with(b"PCPROF1"));
    let mut input = output.as_slice();
    p::read_hello(&mut input).unwrap();
    assert_eq!(
        requests[0].read_response(&mut input).unwrap(),
        p::Response::Loaded
    );
    assert_eq!(
        requests[1].read_response(&mut input).unwrap(),
        p::Response::Profiles(vec![predict("x"), predict("longer")])
    );
    assert_eq!(
        requests[2].read_response(&mut input).unwrap(),
        p::Response::TokenIds(vec![97, 0x1f43c])
    );
    assert_eq!(
        requests[3].read_response(&mut input).unwrap(),
        p::Response::Profiles(vec![])
    );
    assert!(input.is_empty());
}

#[test]
fn profiler_checks_hello_json_task_count_and_reply_shape() {
    assert!(p::read_hello(&mut &b"PCPROF0"[..]).is_err());
    assert!(p::read_hello(&mut &b"PCPROF"[..]).is_err());
    let unknown = framing::encode(100, |out| out.write_all(br#"{"Load":{}}"#)).unwrap();
    assert!(p::read_request(&mut unknown.as_slice()).is_err());
    let many = p::Request::Profile {
        texts: vec![String::new(); p::MAX_TEXTS + 1],
    };
    assert!(many.encode().is_err());
    let bytes = framing::encode(p::MAX_FRAME, |out| {
        serde_json::to_writer(out, &many).map_err(Into::into)
    })
    .unwrap();
    assert!(p::read_request(&mut bytes.as_slice()).is_err());

    let one = p::Request::Profile {
        texts: vec!["a".into()],
    };
    let two = p::Request::Profile {
        texts: vec!["a".into(), "b".into()],
    };
    let output = serve(&[load(), one]);
    let mut input = output.as_slice();
    p::read_hello(&mut input).unwrap();
    load().read_response(&mut input).unwrap();
    assert_eq!(input.len(), 4 + 1 + 165 * 8);
    assert_eq!(
        two.read_response(&mut input).unwrap_err().kind,
        p::ErrorKind::EngineFailure
    );
}

#[test]
fn transport_or_invalid_scores_never_report_asset_corruption() {
    let profile = p::Request::Profile {
        texts: vec!["a".into()],
    };
    for bytes in [
        b"".as_slice(),
        b"\x01",
        b"\x01\0\0\0",
        b"\xff\xff\xff\xff",
        b"\x01\0\0\0\x82",
        b"\x03\0\0\0\x84{}",
    ] {
        assert_eq!(
            load().read_response(&mut &bytes[..]).unwrap_err().kind,
            p::ErrorKind::EngineFailure
        );
    }
    for n in [164, 165, 166] {
        let frame = framing::encode(p::MAX_FRAME, |out| {
            out.write_all(&[0x82])?;
            out.write_all(&vec![0; n * 8])
        })
        .unwrap();
        assert_eq!(
            profile
                .read_response(&mut frame.as_slice())
                .unwrap_err()
                .kind,
            p::ErrorKind::EngineFailure
        );
    }
    let output = serve(&[
        load(),
        p::Request::Profile {
            texts: vec!["a".into()],
        },
    ]);
    let mut input = output.as_slice();
    p::read_hello(&mut input).unwrap();
    load().read_response(&mut input).unwrap();
    for (i, value) in [(0, f64::NAN), (133, -1.0), (164, f64::INFINITY)] {
        let mut bad = input.to_vec();
        bad[5 + 8 * i..5 + 8 * (i + 1)].copy_from_slice(&value.to_le_bytes());
        assert_eq!(
            profile.read_response(&mut bad.as_slice()).unwrap_err().kind,
            p::ErrorKind::EngineFailure
        );
    }
}

#[test]
fn corrupt_load_clears_previous_model_and_runtime_errors_are_separate() {
    let requests = [
        load(),
        p::Request::Profile {
            texts: vec!["fail".into()],
        },
        p::Request::Load {
            model_path: "bad".into(),
            tokenizer_path: "tokenizer".into(),
        },
        p::Request::TokenIds { text: "x".into() },
    ];
    let output = serve(&requests);
    let mut input = output.as_slice();
    p::read_hello(&mut input).unwrap();
    load().read_response(&mut input).unwrap();
    assert_eq!(
        requests[1].read_response(&mut input).unwrap_err(),
        p::ErrorReply::engine("runtime failed")
    );
    let mut wrong = input;
    assert_eq!(
        requests[3].read_response(&mut wrong).unwrap_err().kind,
        p::ErrorKind::EngineFailure
    );
    assert_eq!(
        requests[2].read_response(&mut input).unwrap_err(),
        p::ErrorReply::corrupt("bad hash")
    );
    assert_eq!(
        requests[3].read_response(&mut input).unwrap_err().kind,
        p::ErrorKind::EngineFailure
    );
}

#[test]
fn missing_or_wrong_hash_is_a_corrupt_asset() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let bad = p::read_assets(&manifest, &manifest).unwrap_err();
    assert_eq!(bad.kind, p::ErrorKind::CorruptAsset);
    assert!(bad.message.contains("sha256"));
    let missing = manifest.with_file_name("missing-model.int8.onnx");
    assert_eq!(
        p::read_assets(&missing, &manifest).unwrap_err().kind,
        p::ErrorKind::CorruptAsset
    );
}
