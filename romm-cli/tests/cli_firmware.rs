#![allow(deprecated)]

use assert_cmd::Command;
use httpmock::Method::{GET, POST};
use httpmock::MockServer;

const BODY: &str = r#"[{"id":3,"platform_id":7,"file_name":"scph5501.bin","file_name_no_tags":"scph5501.bin","file_name_no_ext":"scph5501","file_extension":"bin","file_path":"bios/ps/scph5501.bin","file_size_bytes":10,"full_path":"","is_verified":true,"crc_hash":"","md5_hash":"MD5","sha1_hash":"","missing_from_fs":false,"created_at":"","updated_at":""}]"#;

fn cmd(server: &MockServer) -> Command {
    let mut c = Command::cargo_bin("romm-cli").unwrap();
    c.env("API_BASE_URL", server.base_url())
        .env("API_USE_HTTPS", "false")
        .env("API_TOKEN", "test-token");
    c
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "romm-cli-fw-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn firmware_list_json() {
    let server = MockServer::start_async().await;
    let _m = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/firmware")
                .query_param("platform_id", "7");
            then.status(200)
                .header("content-type", "application/json")
                .body(BODY.replace("MD5", ""));
        })
        .await;
    cmd(&server)
        .args(["firmware", "list", "--platform-id", "7", "--json"])
        .assert()
        .success()
        .stdout(predicates::str::contains(r#""file_name": "scph5501.bin""#));
}

#[tokio::test]
async fn firmware_download_places_file_in_dir_and_is_idempotent() {
    let server = MockServer::start_async().await;
    let bytes = b"0123456789";
    let md5 = format!("{:x}", md5::compute(bytes));
    let _list = server
        .mock_async(|when, then| {
            when.method(GET).path("/api/firmware");
            then.status(200)
                .header("content-type", "application/json")
                .body(BODY.replace("MD5", &md5));
        })
        .await;
    let content = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/firmware/3/content/scph5501.bin");
            then.status(200).body(bytes);
        })
        .await;
    let dir = tmp("dl");
    for _ in 0..2 {
        cmd(&server)
            .args(["firmware", "download", "--dir", dir.to_str().unwrap()])
            .assert()
            .success();
    }
    assert_eq!(std::fs::read(dir.join("scph5501.bin")).unwrap(), bytes);
    assert_eq!(content.hits_async().await, 1, "second run must be a no-op");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn firmware_upload_posts_multipart() {
    let server = MockServer::start_async().await;
    let up = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/api/firmware")
                .query_param("platform_id", "7");
            then.status(200)
                .header("content-type", "application/json")
                .body(format!(
                    r#"{{"uploaded":1,"firmware":{}}}"#,
                    BODY.replace("MD5", "")
                ));
        })
        .await;
    let dir = tmp("up");
    let f = dir.join("scph5501.bin");
    std::fs::write(&f, b"0123456789").unwrap();
    cmd(&server)
        .args([
            "firmware",
            "upload",
            "--platform-id",
            "7",
            f.to_str().unwrap(),
        ])
        .assert()
        .success();
    assert_eq!(up.hits_async().await, 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn firmware_download_uses_preset_bios_dir() {
    let server = MockServer::start();
    let bytes = b"0123456789";
    let md5 = format!("{:x}", md5::compute(bytes));
    let _list = server.mock(|when, then| {
        when.method(GET).path("/api/firmware");
        then.status(200)
            .header("content-type", "application/json")
            .body(BODY.replace("MD5", &md5));
    });
    let _content = server.mock(|when, then| {
        when.method(GET)
            .path("/api/firmware/3/content/scph5501.bin");
        then.status(200).body(bytes);
    });
    let root = tmp("preset");
    cmd(&server)
        .args(["firmware", "download", "--preset", "emudeck", "--root"])
        .arg(&root)
        .assert()
        .success();
    assert_eq!(
        std::fs::read(root.join("bios/scph5501.bin")).unwrap(),
        bytes
    );
}
