#![allow(deprecated)]

use assert_cmd::Command;
use httpmock::Method::{GET, POST};
use httpmock::MockServer;

fn cmd(server: &MockServer) -> Command {
    let mut c = Command::cargo_bin("romm-cli").unwrap();
    c.env("API_BASE_URL", server.base_url())
        .env("API_USE_HTTPS", "false")
        .env("API_TOKEN", "test-token")
        .env_remove("ROMM_PRESET_ROOT");
    c
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "romm-cli-preset-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rom_json(id: u64, slug: &str, name: &str, size: usize) -> String {
    format!(
        r#"{{"id":{id},"platform_id":1,"platform_slug":"{slug}","platform_fs_slug":"{slug}","platform_custom_name":null,"platform_display_name":null,"fs_name":"{name}.gba","fs_name_no_tags":"{name}","fs_name_no_ext":"{name}","fs_extension":"gba","fs_path":"x","fs_size_bytes":{size},"name":"{name}","slug":null,"summary":null,"path_cover_small":null,"path_cover_large":null,"url_cover":null,"is_unidentified":false,"is_identified":true}}"#
    )
}

#[test]
fn preset_list_names_emudeck() {
    let server = MockServer::start();
    cmd(&server)
        .args(["preset", "list"])
        .assert()
        .success()
        .stdout(predicates::str::contains("emudeck"));
}

#[test]
fn preset_show_resolves_dirs_from_root() {
    let server = MockServer::start();
    let root = tmp("show");
    cmd(&server)
        .args(["preset", "show", "emudeck", "--root"])
        .arg(&root)
        .assert()
        .success()
        .stdout(predicates::str::contains(
            root.join("bios").display().to_string(),
        ));
}

#[test]
fn preset_unknown_name_fails() {
    let server = MockServer::start();
    cmd(&server)
        .args(["preset", "show", "nope"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("unknown preset"));
}

#[test]
fn preset_manifest_matches_saves_by_name() {
    let server = MockServer::start();
    let list = format!(
        r#"{{"items":[{}],"total":1,"limit":9999,"offset":0}}"#,
        rom_json(42, "gba", "Metroid", 3)
    );
    let _m = server.mock(|when, then| {
        when.method(GET).path("/api/roms");
        then.status(200)
            .header("content-type", "application/json")
            .body(&list);
    });
    let root = tmp("manifest");
    let mg = root.join("saves/mgba/saves");
    std::fs::create_dir_all(&mg).unwrap();
    std::fs::write(mg.join("Metroid.sav"), b"x").unwrap();
    std::fs::write(mg.join("Other.sav"), b"x").unwrap();
    let out = root.join("m.json");
    cmd(&server)
        .args(["preset", "manifest", "emudeck", "--root"])
        .arg(&root)
        .arg("--out")
        .arg(&out)
        .assert()
        .success()
        .stderr(predicates::str::contains("1 save file(s) not matched"));
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(v["saves"][0]["rom_id"], 42);
    assert_eq!(v["saves"][0]["emulator"], "mgba");
    assert_eq!(v["saves"].as_array().unwrap().len(), 1);
}

#[test]
fn periodic_syncs_roms_and_bios_into_preset_dirs_and_is_idempotent() {
    let server = MockServer::start();
    let list = format!(
        r#"{{"items":[{}],"total":1,"limit":9999,"offset":0}}"#,
        rom_json(7, "gba", "Game", 3)
    );
    let _roms = server.mock(|when, then| {
        when.method(GET).path("/api/roms");
        then.status(200)
            .header("content-type", "application/json")
            .body(&list);
    });
    let dl = server.mock(|when, then| {
        when.method(GET).path("/api/roms/download");
        then.status(200).body("abc");
    });
    let md5 = format!("{:x}", md5::compute(b"0123456789"));
    let fw = format!(
        r#"[{{"id":3,"platform_id":7,"file_name":"gba_bios.bin","file_name_no_tags":"gba_bios.bin","file_name_no_ext":"gba_bios","file_extension":"bin","file_path":"x","file_size_bytes":10,"full_path":"","is_verified":true,"crc_hash":"","md5_hash":"{md5}","sha1_hash":"","missing_from_fs":false,"created_at":"","updated_at":""}}]"#
    );
    let _fwl = server.mock(|when, then| {
        when.method(GET).path("/api/firmware");
        then.status(200)
            .header("content-type", "application/json")
            .body(&fw);
    });
    let _fwc = server.mock(|when, then| {
        when.method(GET)
            .path("/api/firmware/3/content/gba_bios.bin");
        then.status(200).body("0123456789");
    });
    let root = tmp("periodic");
    for _ in 0..2 {
        cmd(&server)
            .args(["periodic", "--no-saves", "--preset", "emudeck", "--root"])
            .arg(&root)
            .assert()
            .success();
    }
    assert_eq!(
        std::fs::read(root.join("roms/gba/Game.gba")).unwrap(),
        b"abc"
    );
    assert_eq!(
        std::fs::read(root.join("bios/gba_bios.bin")).unwrap(),
        b"0123456789"
    );
    dl.assert_hits(1);
}

#[test]
fn periodic_reports_failure_when_rom_download_fails_but_still_does_bios() {
    let server = MockServer::start();
    let list = format!(
        r#"{{"items":[{}],"total":1,"limit":9999,"offset":0}}"#,
        rom_json(7, "gba", "Game", 3)
    );
    let _roms = server.mock(|when, then| {
        when.method(GET).path("/api/roms");
        then.status(200)
            .header("content-type", "application/json")
            .body(&list);
    });
    let _dl = server.mock(|when, then| {
        when.method(GET).path("/api/roms/download");
        then.status(500);
    });
    let _fwl = server.mock(|when, then| {
        when.method(GET).path("/api/firmware");
        then.status(200)
            .header("content-type", "application/json")
            .body("[]");
    });
    let root = tmp("periodic-fail");
    cmd(&server)
        .args(["periodic", "--no-saves", "--roms-dir"])
        .arg(root.join("r"))
        .arg("--bios-dir")
        .arg(root.join("b"))
        .assert()
        .failure()
        .stdout(predicates::str::contains("bios: downloaded=0"));
}

#[test]
fn periodic_uploads_preset_saves_matched_by_name() {
    let server = MockServer::start();
    let list = format!(
        r#"{{"items":[{}],"total":1,"limit":9999,"offset":0}}"#,
        rom_json(42, "gba", "Metroid", 3)
    );
    let _roms = server.mock(|when, then| {
        when.method(GET).path("/api/roms");
        then.status(200)
            .header("content-type", "application/json")
            .body(&list);
    });
    let negotiate = server.mock(|when, then| {
        when.method(POST)
            .path("/api/sync/negotiate")
            .body_contains("\"rom_id\":42")
            .body_contains("\"emulator\":\"mgba\"");
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"session_id":5,"operations":[{"action":"upload","rom_id":42,"save_id":null,"file_name":"Metroid.sav","slot":null,"emulator":"mgba","reason":"client newer","server_updated_at":null,"server_content_hash":null}],"total_upload":1,"total_download":0,"total_conflict":0,"total_no_op":0}"#,
            );
    });
    let upload = server.mock(|when, then| {
        when.method(POST)
            .path("/api/saves")
            .query_param("rom_id", "42")
            .query_param("device_id", "dev-1")
            .query_param("session_id", "5");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"id":1}"#);
    });
    let complete = server.mock(|when, then| {
        when.method(POST).path("/api/sync/sessions/5/complete");
        then.status(200)
            .header("content-type", "application/json")
            .body(
                r#"{"session":{"id":5,"device_id":"dev-1","user_id":1,"status":"COMPLETED","initiated_at":"2026-01-01T00:00:00Z","completed_at":"2026-01-01T00:00:01Z","operations_planned":1,"operations_completed":1,"operations_failed":0,"error_message":null,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:01Z"},"play_session_ingest":null}"#,
            );
    });
    let root = tmp("periodic-saves");
    let mg = root.join("saves/mgba/saves");
    std::fs::create_dir_all(&mg).unwrap();
    std::fs::write(mg.join("Metroid.sav"), b"save-bytes").unwrap();
    cmd(&server)
        .args([
            "periodic",
            "--no-roms",
            "--no-bios",
            "--device-id",
            "dev-1",
            "--preset",
            "emudeck",
            "--root",
        ])
        .arg(&root)
        .assert()
        .success()
        .stdout(predicates::str::contains("session_id"));
    negotiate.assert();
    upload.assert();
    complete.assert();
}
