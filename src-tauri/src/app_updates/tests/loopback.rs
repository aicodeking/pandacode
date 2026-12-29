//! Run from the checkout on macOS with
//! cargo rustc --locked --manifest-path src-tauri/Cargo.toml --lib --profile test --features tauri/test -- --cfg updater_loopback
//! then run the emitted test binary with the filter app_updates::tests::loopback.
//! The mock runtime needs the optional tauri/test feature, absent from normal builds.

use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{fs, time::Duration};
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri_plugin_updater::UpdaterExt;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

// A gzip tar of Fixture.app/Contents/version containing "new", signed once with
// a discarded Minisign key and the trusted comment version:2.0.0.
const PACKAGE: &str = "H4sIAAAAAAAC/+3NsQ3CMAAEQI/CBMTIgQWQ2COFizROlDjA+FhUiBohIe6af33zl/FetyXvh3nuzlOpudS1u+ZlHacSPiQ2p75/ZvOeTXrpbT+kdIxhF8MXbGsdlnYf/lPJtwAAAAAAAAAAAMDveQAsqnp5ACgAAA==";
const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IGRpc3Bvc2FibGUgdGVzdCBrZXkKUldSc2IyOXdZbUZqYStTZEVxNGZQQ3hzZ1BWK3J5TzlsWUNHa1FvYmFlUDE3VFRuOS9RY0lTNmUK";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IGZpeHR1cmUKUlVSc2IyOXdZbUZqYTNoS0E2VzErWU90b0xNYzljSWVZaXJKSWdlVS8xejJQNWgzM0RZLy90c0VTZVl5K3plK2RiZjJLNmdkREp4LzhJV3ByRmFHMHA4VGFZc0lqSG8rV0FFPQp0cnVzdGVkIGNvbW1lbnQ6IHZlcnNpb246Mi4wLjAKZnprUVVZRHRuc3MrR1BHa2NvcllKZVY3V0FyZk41alV6S1hmZmxYZy9IQVQrWWxxTFlxdTE1L2I0Zzh5NGdBZjlrQXFSSldadWJFNDdVTjh1d2h0REE9PQo=";

#[tokio::test]
async fn verified_download_survives_refusal_and_installs_only_in_a_fixture() {
    run_fixture("2.0.0").await;
}

#[tokio::test]
async fn a_manifest_cannot_relabel_a_signed_package() {
    run_fixture("2.0.1").await;
}

async fn run_fixture(version: &str) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let package = STANDARD.decode(PACKAGE).unwrap();
    let mut corrupt = package.clone();
    corrupt[0] ^= 1;
    let manifest = json!({"version":version,"url":format!("{url}/package"),"signature":SIGNATURE});
    let mut bodies = vec![manifest.to_string().into_bytes()];
    if version == "2.0.0" {
        bodies.extend([corrupt, package.clone()]);
    }
    bodies.push(package.clone());
    let server = tokio::spawn(async move {
        for body in bodies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(&mut socket).lines();
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.is_empty() {
                    break;
                }
            }
            let headers = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        }
    });

    let mut context = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        json!({
            "pubkey": KEY, "endpoints": [url], "dangerousInsecureTransportProtocol": true,
            "requireSignedVersion": true
        }),
    );
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "test", Default::default())
        .build()
        .unwrap();
    let view = app.get_webview(window.label()).unwrap();
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&root).unwrap();
    let bundle = root.join("Fixture.app");
    let executable = bundle.join("Contents/MacOS/fixture");
    assert_eq!(
        tauri_plugin_updater::extract_path_from_executable(&executable).unwrap(),
        bundle
    );
    let updater = view
        .updater_builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .executable_path(executable)
        .build()
        .unwrap();
    let update = updater.check().await.unwrap().unwrap();
    assert_eq!(update.version, version);
    if version != "2.0.0" {
        let rid = view.resources_table().add(update);
        let expected = tauri_plugin_updater::Error::SignedVersionMismatch {
            signed: "2.0.0".into(), announced: version.into(),
        };
        assert_eq!(download(&view, rid, |_| {}).await.unwrap_err(), expected.to_string());
        server.await.unwrap();
        assert_eq!(view.resources_table().names().count(), 1, "no installable download");
        assert!(!bundle.exists());
        fs::remove_dir_all(root).unwrap();
        return;
    }
    let expected = update.verify(&[0]).unwrap_err().to_string();
    let rid = view.resources_table().add(update);
    assert_eq!(download(&view, rid, |_| {}).await.unwrap_err(), expected);
    assert_eq!(view.resources_table().names().count(), 1);
    assert!(!bundle.exists());

    let failed = download(&view, rid, |_| {}).await.unwrap();
    let mut progress = Vec::new();
    let ready = download(&view, rid, |n| progress.push(n)).await.unwrap();
    server.await.unwrap();
    assert_eq!(progress.last(), Some(&100));
    view.resources_table().close(rid).unwrap();

    let _test = EngineHold::new();
    let (state, _) = crate::concurrent_task_tests::test_state();
    let held = || { assert!(engines_held()); Ok(()) };
    let (mut guard, file) = claim_download(&view, failed, &state, version).unwrap();
    // The target does not yet exist, so the real installer fails before swapping.
    let error = guard.replace_held(held, || file.update.install(&file.bytes).map_err(|e| e.to_string())).unwrap_err();
    assert_eq!(status_json("1")["error"], error);
    assert!(!engines_held());
    let phone = claim(Owner::Phone).unwrap();
    assert!(matches!(claim_download(&view, ready, &state, version), Err(AdmissionError::Busy(_))));
    drop(phone);
    {
        let _claim = crate::schedules::claim_cleanup().enter().await;
        assert!(matches!(claim_download(&view, ready, &state, version), Err(AdmissionError::Busy(_))));
        assert!(view.resources_table().has(ready));
        assert!(!engines_held());
    }

    fs::create_dir(&bundle).unwrap();
    fs::write(bundle.join("old"), b"old").unwrap();
    let (mut guard, file) = claim_download(&view, ready, &state, version).unwrap();
    assert!(!view.resources_table().has(ready));
    assert_eq!(file.bytes, package);
    guard.replace_held(held, || file.update.install(&file.bytes).map_err(|e| e.to_string())).unwrap();
    assert!(!bundle.join("old").exists());
    assert_eq!(fs::read(bundle.join("Contents/version")).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
}
