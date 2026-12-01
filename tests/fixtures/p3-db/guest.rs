use wasip3::http::types::{ErrorCode, Fields, Request, Response};
use wasip3::{wit_future, wit_stream};
mod db {
    wit_bindgen::generate!({ path: "wit", world: "db-test", generate_all });
}
use db::calcit::db::{kv, sql, types::DbError};
fn open_uncommitted_write() {
    let tx = sql::tx_begin().unwrap();
    sql::tx_exec(tx, "INSERT INTO pending VALUES (1)", &[]).unwrap();
}

struct Probe;
wasip3::http::service::export!(Probe);
impl wasip3::exports::http::handler::Guest for Probe {
    async fn handle(req: Request) -> Result<Response, ErrorCode> {
        let path = req.get_path_with_query().unwrap_or_default();
        let (status, data) = match path.as_str() {
            "/authority" => (200, req.get_authority().unwrap().into_bytes()),
            "/create-event" => {
                let now = wasip3::clocks::system_clock::now();
                let id = wasip3::random::random::get_random_u64();
                let key = format!("app:event:{id:016x}");
                kv::set(&key, &now.seconds.to_be_bytes(), None).unwrap();
                (201, key.into_bytes())
            }
            key if key.starts_with("/event/") => {
                let key = format!("app:event:{}", &key["/event/".len()..]);
                match kv::get(&key).unwrap() {
                    Some(value) => (200, value),
                    None => (404, vec![]),
                }
            }
            "/write" => {
                kv::set("app:key", &[0, 255, 65], None).unwrap();
                (201, vec![])
            }
            "/read" => (200, kv::get("app:key").unwrap().unwrap()),
            "/deny" => {
                assert!(matches!(
                    kv::get("outside:key"),
                    Err(DbError::CapabilityDenied(_))
                ));
                (403, vec![])
            }
            "/leak" => {
                open_uncommitted_write();
                (200, vec![])
            }
            "/ack" | "/ack-wait" => (200, vec![1, 2, 3]),
            "/large" => (200, vec![0; 65 * 1024]),
            "/wait" => {
                open_uncommitted_write();
                let (_keep_open, pending) = wit_future::new(|| Ok(None));
                let _: Result<Option<Fields>, ErrorCode> = pending.await;
                (200, vec![])
            }
            "/trap" => {
                open_uncommitted_write();
                panic!("requested trap")
            }
            _ => (404, vec![]),
        };
        let (mut writer, reader) = wit_stream::new();
        let (sent, trailers) = wit_future::new(|| Ok(None));
        drop(sent);
        let (response, transmission) = Response::new(Fields::new(), Some(reader), trailers);
        response.set_status_code(status).unwrap();
        wasip3::wit_bindgen::spawn_local(async move {
            let _ = writer.write_all(data).await;
        });
        if matches!(path.as_str(), "/ack" | "/large" | "/ack-wait") {
            wasip3::wit_bindgen::spawn_local(async move {
                if transmission.await.is_ok() {
                    if path == "/ack-wait" {
                        open_uncommitted_write();
                        let (_keep_open, pending) = wit_future::new(|| Ok(None));
                        let _: Result<Option<Fields>, ErrorCode> = pending.await;
                    } else {
                        sql::exec("INSERT INTO acknowledged VALUES (1)", &[]).unwrap();
                    }
                }
            });
        }
        Ok(response)
    }
}
