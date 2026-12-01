#![cfg(feature = "wasmtime-db")]

use calcit_bindgen::wasmtime_db::{DbConfig, HttpDbServiceRunner, WasmtimeDbState};
use std::time::Duration;
fn db_guest_component() -> Vec<u8> {
    use std::{fs, process::Command};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        include_str!("fixtures/p3-db/guest.rs"),
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        include_str!("fixtures/p3-db/Cargo.toml"),
    )
    .unwrap();
    fs::write(
        root.join("Cargo.lock"),
        include_str!("fixtures/p3-db/Cargo.lock"),
    )
    .unwrap();
    // Resolve the guest's DB imports against the production WIT and its P2 dependencies.
    fs::create_dir_all(root.join("wit/deps")).unwrap();
    for entry in fs::read_dir("src/wasi_http_wit").unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_some_and(|ext| ext == "wit") {
            fs::copy(&file, root.join("wit/deps").join(file.file_name().unwrap())).unwrap();
        }
    }
    fs::copy("src/wasi_db_wit/db.wit", root.join("wit/deps/db.wit")).unwrap();
    fs::write(
        root.join("wit/world.wit"),
        "package test:db; world db-test { import calcit:db/kv@0.1.0; import calcit:db/sql@0.1.0; }",
    )
    .unwrap();
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
            "target",
        ])
        .status()
        .unwrap();
    assert!(
        status.success(),
        "build P3 guest (requires wasm32-unknown-unknown target)"
    );
    let module =
        fs::read(root.join("target/wasm32-unknown-unknown/release/p3_kv_smoke.wasm")).unwrap();
    wit_component::ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

#[tokio::test]
async fn p3_service_preserves_db_state_permissions_and_turn_cleanup() {
    let bytes = db_guest_component();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p3.sqlite");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("CREATE TABLE pending (id INTEGER)", [])
        .unwrap();
    connection
        .execute("CREATE TABLE acknowledged (id INTEGER)", [])
        .unwrap();
    let state = || {
        WasmtimeDbState::new(
            DbConfig::default()
                .allow_kv_prefix("app:")
                .allow_sql_write(),
            Box::new(calcit_bindgen::wasmtime_db::SqliteSqlBackend::open(&path).unwrap()),
            Box::new(calcit_bindgen::wasmtime_db::InMemoryKvBackend::new()),
        )
    };
    let mut runner = HttpDbServiceRunner::new(&bytes, state(), Some(8 << 20))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        for (path, status, body, leaks) in [
            ("/write", 201, &[][..], 0),
            ("/read", 200, &[0, 255, 65][..], 0),
            ("/deny", 403, &[][..], 0),
            ("/leak", 200, &[][..], 1),
        ] {
            let r = runner
                .handle_request(http::Method::GET, path, vec![], vec![])
                .await
                .unwrap();
            assert_eq!(
                (r.status, r.body.as_slice(), r.leaked_tx_rolled_back),
                (status, body, leaks)
            );
        }
        let epoch_seconds = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        };
        let before = epoch_seconds();
        let created = runner
            .handle_request(http::Method::POST, "/create-event", vec![], vec![])
            .await
            .unwrap();
        let after = epoch_seconds();
        assert_eq!(created.status, 201);
        let key = std::str::from_utf8(&created.body)
            .unwrap()
            .strip_prefix("app:event:")
            .unwrap();
        assert_eq!(key.len(), 16);
        assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
        let saved = runner
            .handle_request(http::Method::GET, &format!("/event/{key}"), vec![], vec![])
            .await
            .unwrap();
        assert_eq!(saved.status, 200);
        assert!(
            (before.min(after)..=before.max(after))
                .contains(&i64::from_be_bytes(saved.body.try_into().unwrap()))
        );
        let ack = runner
            .handle_request(http::Method::GET, "/ack", vec![], vec![])
            .await
            .unwrap();
        assert_eq!(ack.body, [1, 2, 3]);
        let acknowledgements = || {
            connection
                .query_row("SELECT COUNT(*) FROM acknowledged", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(acknowledgements(), 1);
        for (path, headers, authority) in [
            ("/authority", vec![], "localhost"),
            (
                "/authority",
                vec![("Host".into(), b"custom.test".to_vec())],
                "custom.test",
            ),
            ("https://absolute.test/authority", vec![], "absolute.test"),
        ] {
            let r = runner
                .handle_request(http::Method::GET, path, headers, vec![])
                .await
                .unwrap();
            assert_eq!(r.body, authority.as_bytes());
        }
        let err = runner
            .handle_request(http::Method::GET, "/trap", vec![], vec![])
            .await
            .unwrap_err();
        assert!(err.contains("trap"), "{err}");
        assert!(
            runner
                .handle_request(http::Method::GET, "/read", vec![], vec![])
                .await
                .unwrap_err()
                .contains("cannot be reused")
        );
        let mut bounded = HttpDbServiceRunner::new(&bytes, state(), None)
            .await
            .unwrap()
            .with_max_response_body_bytes(64 * 1024);
        let err = bounded
            .handle_request(http::Method::GET, "/large", vec![], vec![])
            .await
            .unwrap_err();
        assert!(err.contains("exceeded limit"), "{err}");
        assert_eq!(acknowledgements(), 1);

        for path in ["/wait", "/ack-wait"] {
            let mut cancelled = HttpDbServiceRunner::new(&bytes, state(), None)
                .await
                .unwrap();
            let turn = cancelled.handle_request(http::Method::GET, path, vec![], vec![]);
            assert!(
                tokio::time::timeout(Duration::from_millis(100), turn)
                    .await
                    .is_err()
            );
            let err = cancelled
                .handle_request(http::Method::GET, "/read", vec![], vec![])
                .await
                .unwrap_err();
            assert!(err.contains("cancelled"), "{err}");
            assert_eq!(cancelled.rollback_open_transactions().unwrap(), 0);
        }
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM pending", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    })
    .await
    .unwrap();
}
