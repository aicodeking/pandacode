use super::*;

#[test]
fn voice_commands_require_local_main_window() {
    let url = reqwest::Url::parse("tauri://localhost/index.html").unwrap();
    assert!(authorized_caller("main", false, &url).is_ok());
    assert!(authorized_caller("tray", false, &url).is_err());
    assert!(authorized_caller("main", true, &url).is_err());
    for origin in [
        "https://remote.example/index.html",
        "https://localhost/index.html",
        "tauri://remote.example/index.html",
    ] {
        assert!(authorized_caller("main", false, &reqwest::Url::parse(origin).unwrap()).is_err());
    }
}

#[test]
fn voice_urls_reject_unsafe_destinations() {
    for url in [
        "https://example.com/v1/audio/transcriptions",
        "http://127.0.0.1:8080/inference",
        "http://[::1]:8080/inference",
    ] {
        assert!(validate_endpoint(url).is_ok(), "{url}");
    }
    for url in [
        "http://example.com/stt",
        "http://localhost/stt",
        "https://user:pass@example.com/stt",
        "https://example.com/stt?key=secret",
        "https://example.com/stt#fragment",
        "file:///tmp/audio",
        "https://example.com/",
        " https://example.com/stt",
    ] {
        assert!(validate_endpoint(url).is_err(), "{url}");
    }
}
