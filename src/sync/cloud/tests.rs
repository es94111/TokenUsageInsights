//! 用記憶體裡的假 S3 測試，只聽這台電腦的連線。

use super::check::{check, Step};
use super::config::{self, Config};
use super::engine::{
    Force, Options, PublishError, Published, PullReport, SeenMap, Space, Status, Wait,
};
use super::place::{Invalid, Place};
use super::s3::S3Store;
use super::seal::{KeyProblem, Keys, OpenError, SyncKey, Type};
use super::secrets::{self, Secrets};
use super::session::{self, Cause, Draft, Others};
use super::{Got, Kind, Store, When};
use crate::sync::device::LocalDevice;
use crate::sync::store::applied_months;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAC: &str = "019b5a00-0000-7000-8000-00000000000a";
const PC: &str = "019b5a00-0000-7000-8000-00000000000b";
const NOW: u64 = 1_800_000_000;
const REPLACE: Force = Force {
    replace: true,
    shrink: false,
};
const SHRINK: Force = Force {
    replace: false,
    shrink: true,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// 什麼都不做，回 503。
    Busy,
    /// 做完了，但回應遺失。
    LoseAnswer,
    /// 電腦時間不對時的回應。
    Skewed,
    Redirect,
    Denied,
    NoBucket,
    /// 回應網頁而不是 S3 的格式。
    WebPage,
    /// 一般網站沒有這個網頁。
    NotFound,
    /// 另一個寫入正在進行。
    InProgress,
    /// 一直不回應。
    Hang,
    /// 這一次照常，問題留給下一次。
    Pass,
}

struct Request {
    method: String,
    key: String,
    headers: Vec<String>,
}

#[derive(Default)]
struct Shared {
    objects: BTreeMap<String, Vec<u8>>,
    log: Vec<Request>,
    /// 方法、名稱的一部分與問題，各用一次。
    faults: Vec<(&'static str, &'static str, Fault)>,
    ignores_conditions: bool,
}

#[derive(Clone)]
struct Server {
    address: std::net::SocketAddr,
    shared: Arc<Mutex<Shared>>,
}

fn etag(body: &[u8]) -> String {
    format!("\"{}\"", &hex::encode(Sha256::digest(body))[..32])
}

fn refusal(status: u16, code: &str) -> Response {
    // 真的 S3 會在錯誤內容裡重複存取金鑰。
    let body = format!(
        "<Error><Code>{code}</Code><AWSAccessKeyId>TESTACCESSKEY</AWSAccessKeyId>\
         <RequestId>REQ1</RequestId></Error>"
    );
    (StatusCode::from_u16(status).unwrap(), body).into_response()
}

async fn answer(
    State(shared): State<Arc<Mutex<Shared>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match reply(&shared, method, uri, headers, body) {
        Some(response) => response,
        None => {
            tokio::time::sleep(Duration::from_secs(60)).await;
            StatusCode::OK.into_response()
        }
    }
}

/// 一直不回應時是 `None`。
fn reply(
    shared: &Mutex<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Option<Response> {
    let mut shared = shared.lock().unwrap();
    let query: BTreeMap<String, String> =
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    assert!(query.contains_key("X-Amz-Signature"), "每個請求都要簽名");
    let path = uri.path().trim_start_matches('/');
    let key = path.strip_prefix("usage").unwrap().trim_start_matches('/');
    let is_list = key.is_empty();
    let name = match is_list {
        true => query["prefix"].clone(),
        false => key.to_string(),
    };
    shared.log.push(Request {
        method: if is_list {
            "LIST".into()
        } else {
            method.to_string()
        },
        key: name.clone(),
        headers: headers.keys().map(ToString::to_string).collect(),
    });
    let kind = shared.log.last().unwrap().method.clone();
    let fault =
        (shared.faults.iter()).position(|(method, part, _)| *method == kind && name.contains(part));
    let fault = fault.map(|index| shared.faults.remove(index).2);
    match fault {
        Some(Fault::Busy) => return Some(refusal(503, "SlowDown")),
        Some(Fault::Skewed) => return Some(refusal(403, "RequestTimeTooSkewed")),
        Some(Fault::Redirect) => return Some(refusal(301, "PermanentRedirect")),
        Some(Fault::Denied) => return Some(refusal(403, "AccessDenied")),
        Some(Fault::NoBucket) => return Some(refusal(404, "NoSuchBucket")),
        Some(Fault::WebPage) => return Some("<html>welcome</html>".into_response()),
        Some(Fault::NotFound) => return Some(StatusCode::NOT_FOUND.into_response()),
        Some(Fault::InProgress) => return Some(refusal(409, "ConditionalRequestConflict")),
        Some(Fault::Hang) => return None,
        Some(Fault::LoseAnswer | Fault::Pass) | None => {}
    }
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let current = shared.objects.get(&name).map(|body| etag(body));
    let response = if is_list {
        let contents: String = (shared.objects.iter())
            .filter(|(key, _)| key.starts_with(&name))
            .map(|(key, body)| {
                let (tag, size) = (etag(body).replace('"', "&quot;"), body.len());
                format!(
                    "<Contents><Key>{key}</Key><LastModified>2026-12-24T00:00:00.000Z</LastModified>\
                     <ETag>{tag}</ETag><Size>{size}</Size><StorageClass>STANDARD</StorageClass></Contents>"
                )
            })
            .collect();
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <Name>usage</Name><Prefix></Prefix><KeyCount>1</KeyCount><MaxKeys>1000</MaxKeys>\
             <IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"
        )
        .into_response()
    } else if method == Method::GET {
        match (shared.objects.get(&name), current) {
            (Some(_), Some(tag)) if header("if-none-match") == Some(&tag) => {
                StatusCode::NOT_MODIFIED.into_response()
            }
            (Some(body), Some(tag)) => ([("etag", tag)], body.clone()).into_response(),
            _ => refusal(404, "NoSuchKey"),
        }
    } else if method == Method::PUT {
        let blocked = !shared.ignores_conditions
            && (header("if-none-match") == Some("*") && current.is_some()
                || header("if-match").is_some_and(|tag| current.as_deref() != Some(tag)));
        if blocked {
            refusal(412, "PreconditionFailed")
        } else {
            shared.objects.insert(name, body.to_vec());
            [("etag", etag(&body))].into_response()
        }
    } else {
        shared.objects.remove(&name);
        StatusCode::NO_CONTENT.into_response()
    };
    Some(match fault {
        Some(Fault::LoseAnswer) => refusal(500, "InternalError"),
        _ => response,
    })
}

impl Server {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let app = axum::Router::new()
            .fallback(answer)
            .layer(axum::extract::DefaultBodyLimit::disable())
            .with_state(shared.clone());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        Self { address, shared }
    }

    fn place(&self) -> Place {
        Place::parse(&format!("http://{}", self.address), "", "usage", "tokens").unwrap()
    }

    fn store(&self) -> S3Store {
        let mut store =
            S3Store::new(&self.place(), "TESTACCESSKEY", "test-secret-not-real").unwrap();
        store.backoff = Duration::from_millis(2);
        store
    }

    fn fault(&self, method: &'static str, part: &'static str, fault: Fault) {
        self.shared
            .lock()
            .unwrap()
            .faults
            .push((method, part, fault));
    }

    fn take_log(&self) -> Vec<Request> {
        std::mem::take(&mut self.shared.lock().unwrap().log)
    }

    fn objects(&self) -> BTreeMap<String, Vec<u8>> {
        self.shared.lock().unwrap().objects.clone()
    }

    fn change(&self, change: impl FnOnce(&mut BTreeMap<String, Vec<u8>>)) {
        change(&mut self.shared.lock().unwrap().objects);
    }
}

/// 一台有自己資料庫的電腦。
struct Computer {
    conn: Connection,
    device: LocalDevice,
    keys: Keys,
    code: String,
    store: S3Store,
    state: Published,
    /// 磁碟上的紀錄；程式當掉後只剩這個。
    saved: Published,
    seen: SeenMap,
    now: u64,
    recent: &'static str,
    titles: bool,
    conditional_writes: bool,
    go_on: std::cell::Cell<bool>,
}

impl Computer {
    fn new(server: &Server, id: &str, code: &str) -> Self {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_db(&conn).unwrap();
        Self {
            conn,
            device: LocalDevice {
                id: id.into(),
                name: if id == MAC { "筆電" } else { "桌機" }.into(),
                auto_sync_folder: None,
            },
            keys: Keys::new(&SyncKey::from_code(code).unwrap()),
            code: code.into(),
            store: server.store(),
            state: Published::default(),
            saved: Published::default(),
            seen: SeenMap::new(),
            now: NOW,
            recent: "2026-11",
            titles: true,
            conditional_writes: true,
            go_on: true.into(),
        }
    }

    fn add(&self, date: &str, session: &str, count: usize) {
        for turn in 0..count {
            self.conn
                .execute(
                    "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id,
                        session_name, turn_no, source_kind, model, delta_input, delta_total)
                     VALUES ('codex', ?1 || 'T00:00:00Z', ?1, ?2, '祕密標題', ?3, 'legacy', 'gpt-5.5',
                        7, 7)",
                    params![date, session, turn as i64],
                )
                .unwrap();
        }
    }

    fn space(&self) -> Space<'_, S3Store> {
        Space {
            store: &self.store,
            keys: &self.keys,
            prefix: "tokens/",
            conditional_writes: self.conditional_writes,
        }
    }

    fn publish_with(&mut self, force: Force) -> Result<usize, PublishError> {
        let mut state = self.state.clone();
        let mut saved = self.saved.clone();
        let options = Options {
            recent: self.recent,
            titles: self.titles,
            force,
            now: self.now,
            go_on: &|| self.go_on.get(),
        };
        let result = self.space().publish(
            &self.conn,
            &self.device,
            &self.seen,
            &mut state,
            &options,
            &mut |state| {
                saved = state.clone();
                Ok(())
            },
        );
        (self.state, self.saved) = (state, saved);
        result
    }

    fn publish(&mut self) -> Result<usize, PublishError> {
        self.publish_with(Force::default())
    }

    fn pull(&mut self) -> Vec<PullReport> {
        let mut seen = std::mem::take(&mut self.seen);
        let mut conn = std::mem::replace(&mut self.conn, Connection::open_in_memory().unwrap());
        let id = self.device.id.clone();
        let reports = (self.space()).pull(&mut conn, &id, &mut seen, &mut |_, _| Ok(()));
        (self.conn, self.seen) = (conn, seen);
        reports.unwrap()
    }

    fn only(&mut self) -> Status {
        let mut reports = self.pull();
        assert_eq!(reports.len(), 1, "{reports:?}");
        reports.remove(0).status
    }

    fn remote(&self) -> Vec<(String, i64)> {
        self.conn
            .prepare("SELECT date, COUNT(*) FROM remote_usage_entries GROUP BY 1 ORDER BY 1")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn tag(&self) -> String {
        self.keys.device_tag(&self.device.id)
    }
}

fn pair(server: &Server) -> (Computer, Computer) {
    let code = SyncKey::generate().to_code();
    let mac = Computer::new(server, MAC, &code);
    (mac, Computer::new(server, PC, &code))
}

fn rows(expected: &[(&str, i64)]) -> Vec<(String, i64)> {
    let rows = expected.iter();
    rows.map(|(date, count)| (date.to_string(), *count))
        .collect()
}

#[test]
fn two_computers_exchange_their_usage() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-10-05", "old", 2);
    mac.add("2026-12-23", "a", 3);
    pc.add("2026-12-23", "b", 4);
    assert_eq!(mac.publish().unwrap(), 5);
    assert_eq!(pc.publish().unwrap(), 4);
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(mac.only(), Status::Updated);
    assert_eq!(pc.remote(), rows(&[("2026-10-05", 2), ("2026-12-23", 3)]));
    assert_eq!(mac.remote(), rows(&[("2026-12-23", 4)]));
    assert_eq!(pc.pull()[0].name.as_deref(), Some("筆電"));

    // 只有改變的那一天重新上傳，舊的內容在對方那裡被取代。
    server.take_log();
    mac.add("2026-12-23", "c", 1);
    mac.conn
        .execute("DELETE FROM usage_entries WHERE date = '2026-10-05'", [])
        .unwrap();
    assert_eq!(mac.publish().unwrap(), 4);
    let puts = server.take_log();
    assert_eq!(
        puts.iter()
            .filter(|request| request.method == "PUT")
            .count(),
        2
    );
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 4)]));
}

#[test]
fn nothing_readable_leaves_this_computer() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "session-secret", 3);
    mac.publish().unwrap();
    pc.publish().unwrap();
    pc.pull();
    let mut names = Vec::new();
    for (name, body) in server.objects() {
        let text = String::from_utf8_lossy(&body).into_owned() + &name;
        for word in [
            "祕密標題",
            "筆電",
            "session-secret",
            "codex",
            "2026",
            MAC,
            PC,
        ] {
            assert!(!text.contains(word), "{name} 看得到 {word}");
        }
        assert!(
            !body.windows(3).any(|part| part == [0x1f, 0x8b, 0x08]),
            "看得到壓縮檔"
        );
        names.push(name);
    }
    assert!(names.iter().all(|name| name.starts_with("tokens/v2/")));
    // MEGA S4 會拒絕 `x-amz-checksum-*`，所以不可以多送標頭。
    let allowed = [
        "accept",
        "content-length",
        "host",
        "if-match",
        "if-none-match",
        "user-agent",
    ];
    for request in server.take_log() {
        let extra = request
            .headers
            .iter()
            .find(|name| !allowed.contains(&name.as_str()));
        assert_eq!(extra, None, "{} {}", request.method, request.key);
    }
    // 選擇不同步標題時，對方也收不到。
    mac.titles = false;
    mac.publish().unwrap();
    pc.pull();
    let title = "SELECT COUNT(*) FROM remote_usage_entries WHERE session_name IS NOT NULL";
    let count: i64 = pc.conn.query_row(title, [], |row| row.get(0)).unwrap();
    assert_eq!(count, 0);
}

#[test]
fn an_idle_round_costs_one_request() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    pc.pull();
    server.take_log();
    assert_eq!(pc.only(), Status::Unchanged);
    assert_eq!(server.take_log().len(), 1);
    // 資料庫重建後，即使目錄沒有改變也要重新讀取。
    pc.conn = Connection::open_in_memory().unwrap();
    crate::db::init_db(&pc.conn).unwrap();
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 1)]));
}

#[test]
fn changed_swapped_and_older_files_are_refused() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-22", "a", 1);
    mac.add("2026-12-23", "b", 2);
    mac.publish().unwrap();
    pc.pull();
    let before = pc.remote();
    let old = server.objects();
    let (manifest, folder) = {
        let space = mac.space();
        (
            space.manifest_key(&mac.tag()),
            space.part_key(&mac.tag(), ""),
        )
    };
    // 換回舊的目錄。
    mac.add("2026-12-23", "c", 1);
    mac.publish().unwrap();
    pc.pull();
    let now = pc.remote();
    assert_ne!(now, before);
    server.change(|objects| *objects = old.clone());
    assert_eq!(pc.only(), Status::RolledBack);
    assert_eq!(pc.remote(), now, "保留上次的資料");

    // 改一個位元組，或把兩份真的檔案對調。
    let parts: Vec<String> = (old.keys())
        .filter(|name| name.starts_with(&folder))
        .cloned()
        .collect();
    assert_eq!(parts.len(), 2);
    for damage in 0..3 {
        server.change(|objects| {
            *objects = old.clone();
            match damage {
                0 => *objects.get_mut(&parts[0]).unwrap().last_mut().unwrap() ^= 1,
                1 => {
                    let (a, b) = (objects[&parts[0]].clone(), objects[&parts[1]].clone());
                    objects.insert(parts[0].clone(), b);
                    objects.insert(parts[1].clone(), a);
                }
                _ => objects.get_mut(&manifest).unwrap()[50] ^= 1,
            }
        });
        // 第一次加入的電腦，沒有舊的紀錄可以比對。
        pc.seen.clear();
        pc.conn = Connection::open_in_memory().unwrap();
        crate::db::init_db(&pc.conn).unwrap();
        assert_eq!(pc.only(), Status::Tampered, "{damage}");
        // 沒有被改過的那一份可以留下，被改過的不行。
        let kept = pc.remote();
        assert!(kept.iter().all(|row| before.contains(row)), "{kept:?}");
        assert!(kept.len() <= usize::from(damage == 0), "{damage}");
    }
}

#[test]
fn another_computer_notices_an_older_version() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    let old = server.objects();
    mac.add("2026-12-23", "b", 1);
    mac.publish().unwrap();
    pc.pull();
    pc.publish().unwrap();
    // 只有這台的目錄被換回舊的；新加入的電腦由另一台的紀錄發現。
    server.change(|objects| objects.extend(old));
    pc.seen.clear();
    let mut fresh = Computer::new(
        &server,
        "019b5a00-0000-7000-8000-00000000000d",
        &SyncKey::generate().to_code(),
    );
    std::mem::swap(&mut fresh.keys, &mut pc.keys);
    let reports = fresh.pull();
    let status = |tag: String| reports.iter().find(|report| report.tag == tag).unwrap();
    let mac_tag = fresh.keys.device_tag(MAC);
    assert_eq!(status(mac_tag).status, Status::RolledBack);
}

#[test]
fn a_copied_identity_stops_until_a_person_decides() {
    let server = Server::start();
    let (mut mac, _) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    // 另一個安裝用同一個 ID，沒有送出的紀錄。
    let (state, saved) = (mac.state.clone(), mac.saved.clone());
    (mac.state, mac.saved) = Default::default();
    let error = mac.publish().unwrap_err();
    assert!(
        matches!(error, PublishError::DuplicateDevice)
            && error.force(Force::default()) == Some(REPLACE)
    );
    mac.publish_with(REPLACE).unwrap();
    // 原本的那一個接著會發現。
    (mac.state, mac.saved) = (state, saved);
    assert!(matches!(mac.publish(), Err(PublishError::DuplicateDevice)));
}

#[test]
fn a_lost_answer_or_a_crash_is_not_another_computer() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    mac.add("2026-12-23", "b", 1);
    // 寫入成功但沒收到回應，重試時條件已經不符。
    server.fault("PUT", "/m/", Fault::LoseAnswer);
    mac.publish().unwrap();
    mac.add("2026-12-23", "c", 1);
    server.fault("PUT", "/o/", Fault::LoseAnswer);
    mac.publish().unwrap();

    // 目錄寫好了，程式還沒記下來就結束：只剩磁碟上的 `pending`。
    mac.store.attempts = 1;
    mac.add("2026-12-23", "d", 1);
    server.fault("PUT", "/m/", Fault::LoseAnswer);
    assert!(mac.publish().is_err());
    mac.state = mac.saved.clone();
    assert!(mac.state.pending.is_some());
    mac.publish().unwrap();
    pc.pull();
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 4)]));
}

#[test]
fn an_interrupted_upload_changes_nothing_for_readers() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    pc.pull();
    mac.store.attempts = 1;
    mac.add("2026-12-23", "b", 1);
    server.fault("PUT", "/m/", Fault::Busy);
    assert!(matches!(mac.publish(), Err(PublishError::Store(error)) if error.is_temporary()));
    assert_eq!(pc.only(), Status::Unchanged);
    // 忙碌時會自己重試。
    mac.store.attempts = 4;
    server.fault("LIST", "", Fault::Busy);
    server.fault("PUT", "/o/", Fault::Busy);
    mac.publish().unwrap();
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 2)]));
}

/// 連線一直斷時，每次都要往前進，不可以每次從頭傳並留下用不到的檔案。
#[test]
fn a_broken_first_round_continues_where_it_stopped() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    for day in 1..=6 {
        mac.add(&format!("2026-12-0{day}"), &format!("s{day}"), 1);
    }
    let count = |server: &Server, method: &str| {
        let log = server.take_log();
        let data = |request: &&Request| request.method == method && request.key.contains("/o/");
        log.iter().filter(data).count()
    };
    (mac.store.attempts, pc.store.attempts) = (1, 1);
    // 目錄寫不進去：資料已經傳好了。
    server.fault("PUT", "/m/", Fault::Busy);
    assert!(mac.publish().is_err());
    assert_eq!(count(&server, "PUT"), 6);
    mac.state = mac.saved.clone();
    mac.publish().unwrap();
    assert_eq!(count(&server, "PUT"), 0, "已經傳好的不必再傳");
    assert_eq!(server.objects().len(), 7);
    assert!(mac.state.uploaded.is_empty());

    // 讀到一半斷線。
    let last = {
        let folder = mac.space().part_key(&mac.tag(), "");
        let all = server.objects();
        server.change(|objects| {
            let first = objects
                .keys()
                .find(|name| name.starts_with(&folder))
                .cloned();
            objects.remove(&first.unwrap());
        });
        all
    };
    assert_eq!(pc.only(), Status::Waiting(Wait::NotArrived));
    let before = pc.remote().len();
    server.change(|objects| *objects = last);
    server.take_log();
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(count(&server, "GET"), 6 - before);
    assert_eq!(pc.remote().len(), 6);
}

#[test]
fn a_write_in_progress_is_not_taken_as_done() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    server.fault("PUT", "/o/", Fault::InProgress);
    server.fault("PUT", "/m/", Fault::InProgress);
    mac.publish().unwrap();
    assert_eq!(pc.only(), Status::Updated);
}

/// 一台的檔案一直讀不到時，其他台照常更新；全部讀不到才算連線失敗。
#[test]
fn one_unreachable_computer_does_not_stop_the_others() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    let mut third = Computer::new(&server, MAC, &SyncKey::generate().to_code());
    third.device.id = "019b5a00-0000-7000-8000-00000000000c".into();
    third.keys = Keys::new(&SyncKey::from_code(&mac.code).unwrap());
    mac.add("2026-12-22", "a", 1);
    third.add("2026-12-23", "b", 1);
    mac.publish().unwrap();
    third.publish().unwrap();
    pc.store.attempts = 1;
    server.fault("GET", "/m/", Fault::Busy);
    let reports = pc.pull();
    let updated = |report: &&PullReport| report.status == Status::Updated;
    assert_eq!(reports.iter().filter(updated).count(), 1, "{reports:?}");
    assert_eq!(pc.remote().len(), 1);
    assert!(pc
        .pull()
        .iter()
        .any(|report| report.status == Status::Updated));
    assert_eq!(pc.remote().len(), 2);
}

/// 同意換掉別人寫的目錄，不代表同意資料變少。
#[test]
fn each_warning_is_confirmed_separately() {
    let server = Server::start();
    let (mut mac, _) = pair(&server);
    mac.add("2026-12-22", "a", 40);
    mac.publish().unwrap();
    (mac.state, mac.saved) = Default::default();
    mac.conn.execute("DELETE FROM usage_entries", []).unwrap();
    mac.add("2026-12-22", "b", 1);
    let first = mac.publish().unwrap_err().force(Force::default());
    assert_eq!(first, Some(REPLACE));
    let second = mac.publish_with(REPLACE).unwrap_err();
    assert!(matches!(second, PublishError::Shrunk(_)));
    let both = second.force(REPLACE).unwrap();
    assert!(both.replace && both.shrink);
    mac.publish_with(both).unwrap();
}

/// 目錄不見、損壞或被換成很大的檔案時，都能恢復，也仍然會檢查資料有沒有變少。
#[test]
fn a_lost_manifest_still_guards_against_losing_rows() {
    let server = Server::start();
    let (mut mac, _) = pair(&server);
    mac.add("2026-12-22", "a", 35);
    mac.publish().unwrap();
    let manifest = mac.space().manifest_key(&mac.tag());
    server.change(|objects| {
        objects.insert(manifest.clone(), vec![0; 5 << 20]);
    });
    let error = mac.publish().unwrap_err();
    assert!(matches!(error, PublishError::Unreadable));
    mac.conn.execute("DELETE FROM usage_entries", []).unwrap();
    mac.add("2026-12-22", "b", 5);
    let error = mac.publish_with(REPLACE).unwrap_err();
    assert!(matches!(error, PublishError::Shrunk(_)));
    server.change(|objects| {
        objects.remove(&manifest);
    });
    assert!(matches!(mac.publish(), Err(PublishError::Shrunk(_))));
    mac.publish_with(SHRINK).unwrap();
}

/// S3 換回舊的目錄，本機資料又變少：同意換掉目錄之後，仍要說會少多少。
#[test]
fn an_older_manifest_does_not_hide_lost_rows() {
    let server = Server::start();
    let (mut mac, _) = pair(&server);
    mac.add("2026-12-22", "a", 1);
    mac.publish().unwrap();
    let old = server.objects();
    mac.add("2026-12-22", "b", 60);
    mac.publish().unwrap();
    server.change(|objects| objects.extend(old));
    mac.conn
        .execute("DELETE FROM usage_entries WHERE session_id = 'b'", [])
        .unwrap();
    let error = mac.publish().unwrap_err();
    assert!(matches!(error, PublishError::Stale));
    let error = mac
        .publish_with(error.force(Force::default()).unwrap())
        .unwrap_err();
    let PublishError::Shrunk(months) = &error else {
        panic!("{error}");
    };
    assert_eq!((months[0].before, months[0].after), (61, 1));
}

/// 沒有回應時只等一次，連續兩台都這樣就不再等其他台。
#[test]
fn a_silent_server_is_given_up_quickly() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    for ix in 0..4 {
        mac.device.id = format!("019b5a00-0000-7000-8000-0000000000c{ix}");
        (mac.state, mac.saved) = Default::default();
        mac.publish().unwrap();
        server.fault("GET", "/m/", Fault::Hang);
    }
    pc.store.stall = Duration::from_millis(300);
    server.take_log();
    let mut seen = SeenMap::new();
    let started = std::time::Instant::now();
    let mut conn = std::mem::replace(&mut pc.conn, Connection::open_in_memory().unwrap());
    let result = (pc.space()).pull(&mut conn, PC, &mut seen, &mut |_, _| Ok(()));
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    let asked = server.take_log();
    let asked = asked.iter().filter(|request| request.method == "GET");
    assert_eq!(asked.count(), 2);
}

/// 使用者中斷或暫停後，正在送的那一輪不可以繼續。
#[test]
fn leaving_stops_the_round_that_is_running() {
    let server = Server::start();
    let (mut mac, _) = pair(&server);
    mac.add("2026-12-22", "a", 1);
    mac.go_on.set(false);
    assert!(matches!(mac.publish(), Err(PublishError::Changed)));
    assert!(server.objects().is_empty());
    mac.go_on.set(true);
    mac.publish().unwrap();
}

#[test]
fn days_join_into_a_month_without_a_gap() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-11-01", "a", 15);
    mac.add("2026-11-30", "b", 15);
    mac.add("2026-12-01", "c", 1);
    mac.publish().unwrap();
    pc.pull();
    let before = pc.remote();
    assert_eq!(applied_months(&pc.conn, MAC).unwrap().len(), 3);
    mac.recent = "2026-12";
    // 少了兩份、多了一份，但筆數相同，不可以當成資料變少。
    mac.publish().unwrap();
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(pc.remote(), before);
    let parts: Vec<_> = applied_months(&pc.conn, MAC).unwrap().into_keys().collect();
    assert_eq!(parts, ["2026-11", "2026-12-01"]);
}

#[test]
fn losing_most_rows_needs_a_person() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-22", "a", 30);
    mac.add("2026-12-23", "b", 5);
    mac.publish().unwrap();
    pc.pull();
    mac.conn
        .execute("DELETE FROM usage_entries WHERE date = '2026-12-22'", [])
        .unwrap();
    let error = mac.publish().unwrap_err();
    assert_eq!(error.force(Force::default()), Some(SHRINK));
    assert!(error.to_string().contains("2026-12 從 35 筆變成 5 筆"));
    assert_eq!(pc.only(), Status::Unchanged);
    mac.publish_with(SHRINK).unwrap();
    pc.pull();
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 5)]));
}

#[test]
fn old_files_are_deleted_after_a_while() {
    let server = Server::start();
    let (mut mac, _) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    mac.add("2026-12-23", "b", 1);
    mac.publish().unwrap();
    assert_eq!(server.objects().len(), 3, "目錄、舊的與新的");
    mac.now += 60 * 60;
    mac.publish().unwrap();
    assert_eq!(server.objects().len(), 3, "還沒滿兩小時");
    mac.now += 60 * 60;
    mac.publish().unwrap();
    assert_eq!(server.objects().len(), 2);
}

#[test]
fn works_without_conditional_writes() {
    let server = Server::start();
    server.shared.lock().unwrap().ignores_conditions = true;
    let report = check(&server.store(), "tokens/");
    assert!(report.failed.is_none() && !report.conditional_writes);
    let (mut mac, mut pc) = pair(&server);
    mac.conditional_writes = false;
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    mac.add("2026-12-23", "b", 1);
    mac.publish().unwrap();
    assert_eq!(pc.only(), Status::Updated);
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 2)]));
}

#[test]
fn a_missing_file_is_waited_for_and_does_not_hide_others() {
    let server = Server::start();
    let (mut mac, mut pc) = pair(&server);
    mac.add("2026-12-23", "a", 1);
    mac.publish().unwrap();
    let folder = mac.space().part_key(&mac.tag(), "");
    let all = server.objects();
    server.change(|objects| objects.retain(|name, _| !name.starts_with(&folder)));
    assert_eq!(pc.only(), Status::Waiting(Wait::NotArrived));
    server.change(|objects| *objects = all);
    // 讀不到時會重讀一次目錄。
    server.fault("GET", "/o/", Fault::Denied);
    server.fault("GET", "/o/", Fault::Denied);
    assert_eq!(pc.only(), Status::Waiting(Wait::Denied));
    assert_eq!(pc.only(), Status::Updated);
    // 對方清掉檔案後，本機的資料還在。
    server.change(BTreeMap::clear);
    assert_eq!(pc.only(), Status::Vanished);
    assert_eq!(pc.remote(), rows(&[("2026-12-23", 1)]));
}

#[test]
fn a_failed_test_names_the_step_and_leaves_nothing_behind() {
    let server = Server::start();
    let mut store = server.store();
    store.attempts = 1;
    let report = check(&store, "tokens/");
    assert!(report.failed.is_none() && report.conditional_writes);
    assert_eq!(report.done.len(), 7);
    assert!(server.objects().is_empty());
    for (method, fault, step, kind) in [
        ("LIST", Fault::Denied, Step::List, Kind::Denied),
        ("LIST", Fault::NoBucket, Step::List, Kind::NoBucket),
        ("LIST", Fault::Redirect, Step::List, Kind::WrongRegion),
        ("LIST", Fault::Skewed, Step::List, Kind::Clock),
        ("LIST", Fault::WebPage, Step::List, Kind::NotS3),
        ("LIST", Fault::NotFound, Step::List, Kind::NotS3),
        ("PUT", Fault::Denied, Step::Write, Kind::Denied),
        ("GET", Fault::Denied, Step::Read, Kind::Denied),
        ("DELETE", Fault::Denied, Step::Delete, Kind::Denied),
    ] {
        server.fault(method, "", fault);
        let report = check(&store, "tokens/");
        let (failed, error) = report.failed.unwrap();
        assert_eq!((failed, error.kind), (step, kind), "{method} {fault:?}");
        let text = format!("{error} {error:?}");
        assert!(
            !text.contains("TESTACCESSKEY") && !text.contains("Signature"),
            "{text}"
        );
        assert!(server.objects().is_empty(), "{method} 留下測試檔案");
    }
    // 沒有人在聽的連接埠。
    let place = Place::parse("http://127.0.0.1:9", "", "usage", "").unwrap();
    let mut store = S3Store::new(&place, "a", "b").unwrap();
    store.attempts = 1;
    assert_eq!(check(&store, "").failed.unwrap().1.kind, Kind::Offline);
}

#[test]
fn settings_are_checked_before_anything_is_sent() {
    let parse = |endpoint: &str, bucket: &str, prefix: &str| {
        Place::parse(endpoint, "", bucket, prefix).map(|place| (place.region, place.prefix))
    };
    let ok = |region: &str, prefix: &str| Ok((region.to_string(), prefix.to_string()));
    let mega = "https://s3.eu-amsterdam-1.megas4.com";
    assert_eq!(
        parse(mega, "usage", " /tokens/a/ "),
        ok("us-east-1", "tokens/a/")
    );
    assert_eq!(
        parse("https://s3.eu-west-1.amazonaws.com/", "usage", ""),
        ok("eu-west-1", "")
    );
    // 自架的主機剛好和 bucket 同名。
    let own = "https://minio.example.com";
    assert_eq!(parse(own, "minio", ""), ok("us-east-1", ""));
    const LONG: &str = match std::str::from_utf8(&[b'a'; 201]) {
        Ok(text) => text,
        Err(_) => unreachable!(),
    };
    let r2 = "https://abc.r2.cloudflarestorage.com";
    assert_eq!(parse(r2, "usage", ""), ok("auto", ""));
    for (endpoint, bucket, prefix, problem) in [
        ("s3.example.com", "usage", "", Invalid::EndpointFormat),
        ("ftp://s3.example.com", "usage", "", Invalid::EndpointFormat),
        ("http://s3.example.com", "usage", "", Invalid::NeedsHttps),
        ("http://localhost:9000", "usage", "", Invalid::NeedsHttps),
        (
            "https://key:secret@s3.example.com",
            "usage",
            "",
            Invalid::CredentialsInUrl,
        ),
        (
            "https://s3.example.com/?a=b",
            "usage",
            "",
            Invalid::CredentialsInUrl,
        ),
        (
            "https://s3.example.com/usage",
            "usage",
            "",
            Invalid::BucketInEndpoint,
        ),
        (
            "https://usage.s3.example.com",
            "usage",
            "",
            Invalid::BucketInEndpoint,
        ),
        (
            "https://s3.example.com/x",
            "usage",
            "",
            Invalid::EndpointHasPath,
        ),
        (mega, "Usage", "", Invalid::BucketName),
        (mega, "a.b.c", "", Invalid::BucketName),
        (mega, "usage", "a/../b", Invalid::Prefix),
        (mega, "usage", "中文", Invalid::Prefix),
        (mega, "usage", LONG, Invalid::PrefixTooLong),
    ] {
        assert_eq!(
            parse(endpoint, bucket, prefix),
            Err(problem),
            "{endpoint} {bucket}"
        );
    }
}

#[test]
fn the_sync_key_survives_typing_and_rejects_typos() {
    let key = SyncKey::generate();
    let code = key.to_code();
    assert_eq!(code.len(), 70);
    let typed = code
        .to_lowercase()
        .replace('-', " ")
        .replace('0', "o")
        .replace('1', "l");
    let same = SyncKey::from_code(&typed).unwrap();
    assert_eq!(*same.to_code(), *code);
    let problem = |code: &str| SyncKey::from_code(code).err();
    assert_eq!(problem("hello"), Some(KeyProblem::NotAKey));
    assert_eq!(problem(&code[..60]), Some(KeyProblem::Incomplete));
    let mut wrong = code.to_string();
    let other = if &wrong[11..12] == "2" { "3" } else { "2" };
    wrong.replace_range(11..12, other);
    assert_eq!(problem(&wrong), Some(KeyProblem::Typo));

    let (mine, other) = (Keys::new(&key), Keys::new(&SyncKey::generate()));
    let sealed = mine.seal(Type::Part, "a", b"text");
    assert_eq!(mine.open(Type::Part, "a", &sealed), Ok(b"text".to_vec()));
    assert_eq!(
        mine.open(Type::Part, "b", &sealed),
        Err(OpenError::Rejected)
    );
    assert_eq!(
        mine.open(Type::Manifest, "a", &sealed),
        Err(OpenError::NotOurs)
    );
    assert_eq!(
        other.open(Type::Part, "a", &sealed),
        Err(OpenError::OtherKey)
    );
}

/// 看板關閉時不可以等到重試結束。
#[test]
fn stopping_ends_a_retry_at_once() {
    let place = Place::parse("http://127.0.0.1:9", "", "usage", "").unwrap();
    let mut store = S3Store::new(&place, "a", "b").unwrap();
    store.backoff = Duration::from_secs(60);
    store.attempts = 50;
    let stop = store.stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let started = std::time::Instant::now();
    assert!(store.list("x").is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn unsafe_names_never_become_requests() {
    let server = Server::start();
    let store = server.store();
    for name in ["", "/", "a//b", "a/../b", "./a"] {
        assert!(store.delete(name).is_err(), "{name}");
        assert!(store.put(name, b"x", &When::Always).is_err());
        assert!(store.get(name, 1, None).is_err());
    }
    assert!(server.take_log().is_empty());
    store.put("tokens/big", &[0; 100], &When::Always).unwrap();
    assert_eq!(
        store.get("tokens/big", 99, None).unwrap_err().kind,
        Kind::TooLarge
    );
    assert!(matches!(
        store.get("tokens/none", 9, None),
        Ok(Got::Missing)
    ));
}

/// 從填寫設定到兩台電腦看到彼此，走和面板相同的函式。
#[test]
fn the_panel_saves_tests_and_syncs() {
    let server = Server::start();
    let root = std::env::temp_dir().join(format!("tui-cloud-{}", uuid::Uuid::now_v7()));
    let code = SyncKey::generate().to_code().to_string();
    let make = |name: &str, date: &str| {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let database = folder.join("token_usage_insights.db");
        let conn = Connection::open(&database).unwrap();
        crate::db::init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO usage_entries (assistant_type, timestamp, date, session_id, turn_no,
                source_kind, delta_total) VALUES ('codex', ?1, ?1, ?2, 1, 'legacy', 5)",
            [date, name],
        )
        .unwrap();
        database
    };
    let setup = |database: &std::path::Path, code: &str| {
        let folder = database.parent().unwrap();
        let draft = Draft {
            place: server.place(),
            secrets: Secrets {
                access_key_id: "TESTACCESSKEY".into(),
                secret_access_key: "test-secret-not-real".into(),
                sync_key: code.into(),
            },
            titles: true,
            name: "測試電腦".into(),
        };
        let report = draft.test();
        assert!(report.failed.is_none());
        draft.save(folder, &report).unwrap();
        report.key_ids.len()
    };
    let (one, two) = (make("one", "2026-12-01"), make("two", "2026-12-02"));
    let sync = |database: &std::path::Path| session::sync_now(database, Force::default());
    let error = sync(&one).unwrap_err();
    assert!(error.force.is_none() && matches!(error.cause, Cause::NotSetUp));
    assert_eq!(setup(&one, &code), 0);
    assert_eq!(sync(&one).unwrap(), Others::default());
    assert_eq!(setup(&two, &code), 1, "看得到這裡已經有一把金鑰");
    let all = Others {
        read: 1,
        waiting: 0,
    };
    assert_eq!(sync(&two).unwrap(), all, "讀到一台其他電腦");
    assert_eq!(sync(&one).unwrap(), all);
    // 另一台有新資料卻讀不到時，不可以算成讀到了，也不可以說沒有其他電腦。
    assert_eq!(setup(&two, &code), 1);
    let conn = Connection::open(&two).unwrap();
    conn.execute("UPDATE usage_entries SET delta_total = 6", [])
        .unwrap();
    drop(conn);
    sync(&two).unwrap();
    server.fault("GET", "/m/", Fault::Pass);
    server.fault("GET", "/m/", Fault::Denied);
    let missing = Others {
        read: 0,
        waiting: 1,
    };
    assert_eq!(sync(&one).unwrap(), missing);
    assert_eq!(sync(&one).unwrap(), all);
    let dates = |database: &std::path::Path| {
        let conn = Connection::open(database).unwrap();
        let sql = "SELECT group_concat(date) FROM remote_usage_entries";
        conn.query_row(sql, [], |row| row.get::<_, Option<String>>(0))
            .unwrap()
    };
    assert_eq!(dates(&one).as_deref(), Some("2026-12-02"));
    assert_eq!(dates(&two).as_deref(), Some("2026-12-01"));

    // 設定檔裡沒有祕密；狀態可以給面板讀。
    let folder = one.parent().unwrap();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let content = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&content);
        assert!(
            !text.contains("test-secret") && !text.contains(&code),
            "{path:?}"
        );
    }
    let conn = Connection::open(&one).unwrap();
    let status = crate::sync::auto::saved_status(&conn).unwrap();
    assert!(status.last_success.is_some() && status.error.is_none());
    let saved: Config = config::load(folder).unwrap().unwrap();
    config::save(
        folder,
        &Config {
            paused: true,
            ..saved.clone()
        },
    )
    .unwrap();
    assert_eq!(crate::sync::auto::saved_status(&conn), None);

    // 暫停中再儲存一次，仍然是暫停；推算出來的區域不存下來，換端點才會重新推算。
    setup(&one, &code);
    let again = config::load(folder).unwrap().unwrap();
    assert!(again.paused && again.region.is_empty());

    // 金鑰被換掉時要說明，不可以默默建立第二份。
    config::save(folder, &saved).unwrap();
    let other = SyncKey::generate().to_code().to_string();
    let mut stored = secrets::load(folder).unwrap().unwrap();
    stored.sync_key = other;
    secrets::save(folder, &stored).unwrap();
    let error = sync(&one).unwrap_err();
    assert!(matches!(error.cause, Cause::WrongKey), "{error:?}");

    session::disconnect(folder).unwrap();
    assert!(config::load(folder).unwrap().is_none());
    assert!(secrets::load(folder).unwrap().is_none());
    // 用同一組設定接回來，要認得自己的目錄。
    assert_eq!(setup(&one, &code), 1);
    assert_eq!(sync(&one).unwrap(), all);
    assert_eq!(
        dates(&one).as_deref(),
        Some("2026-12-02"),
        "已經讀到的用量保留"
    );
    drop(conn);
    std::fs::remove_dir_all(root).unwrap();
}
