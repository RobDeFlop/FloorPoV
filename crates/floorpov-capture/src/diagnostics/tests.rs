use super::*;

#[test]
fn cancellation_and_expiry_skip_adapter_and_output_access() {
    let request = Request {
        binary: Path::new("missing"),
        path: Path::new("unused"),
        output: &|| panic!("unexpected writer"),
        video_encoder_preference: "auto",
        video_quality: "high",
        frame_rate: 30,
        bitrate: 8_000_000,
    };
    for canceled in [true, false] {
        let deadline =
            Instant::now() + std::time::Duration::from_secs(if canceled { 60 } else { 0 });
        let result = run(&request, &|| canceled, deadline);
        assert_eq!(result.reason, Reason::Timeout);
        assert_eq!(result.adapter_count, "unknown");
        assert_eq!(result.path, CapturePath::None);
        assert_eq!(result.encoder, EncoderEvidence::None);
        assert_eq!(result.checks.decode_ms, None);
    }
}

#[test]
fn failed_attempts_trace_only_the_step_category_and_retry_policy() {
    use tracing_subscriber::fmt::MakeWriter;

    static LOG: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_level(false)
        .with_writer(|| LOG.make_writer())
        .finish();
    let mut finding = DiagnosticResult::default();
    tracing::subscriber::with_default(subscriber, || {
        let denied = Failure::classify(r"access denied: C:\private\clip.mp4");
        assert_eq!(
            failed_attempt("probe", denied, &finding),
            Some(Reason::Capture)
        );
        for cause in [Failure::Device, Failure::Encoder, Failure::Size] {
            assert_eq!(failed_attempt("probe", cause, &finding), None);
        }
        finding.path = CapturePath::Unknown;
        finding.encoder = EncoderEvidence::Unknown;
        let audio = Failure::classify("error opening audio: private pipe");
        assert_eq!(
            failed_attempt("capture", audio, &finding),
            Some(Reason::Unknown)
        );
        assert_eq!(
            failed_attempt("capture", Failure::Timeout, &finding),
            Some(Reason::Timeout)
        );
    });
    let lines = String::from_utf8(std::mem::take(&mut *LOG.lock().unwrap())).unwrap();
    assert_eq!(lines.lines().count(), 6);
    assert!(lines.contains(r#"step="probe" cause=Access retryable=false"#));
    assert!(lines.contains(r#"step="probe" cause=Device retryable=true"#));
    assert!(lines.contains(r#"step="capture" cause=Audio retryable=false"#));
    assert!(!lines.contains("private"));
}
