//! 收集這台電腦的用量。看板的背景工作、手動同步與桌面程式都走這裡。

use crate::{db, session_search};
use rusqlite::Connection;
use std::{
    fs::{File, TryLockError},
    io::{Read as _, Write as _},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// 同一時間只有一個程式在收集。兩個程式讀同一個記錄檔時，可能把同一筆用量算兩次。
///
/// 放開或程式結束時，作業系統會自動解除，不會留下過期的鎖。
#[must_use]
pub struct Turn {
    _file: File,
}

fn lock_file(conn: &Connection) -> Result<Option<File>, String> {
    // 只在記憶體裡的資料庫，沒有其他程式看得到。
    let Some(database) = conn.path().filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    let path = Path::new(database).with_file_name("collect.lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| format!("無法開啟收集鎖 {}: {error}", path.display()))?;
    Ok(Some(file))
}

/// 等到輪到自己。`stop` 回傳 `true` 時不再等，回傳 `None`。
fn wait_turn(conn: &Connection, stop: &dyn Fn() -> bool) -> Result<Option<Turn>, String> {
    let Some(file) = lock_file(conn)? else {
        let file = File::open(std::env::temp_dir());
        return Ok(file.ok().map(|file| Turn { _file: file }));
    };
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(Turn { _file: file })),
            Err(TryLockError::WouldBlock) if stop() => return Ok(None),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            // 有些網路磁碟不支援鎖。照舊收集，比完全沒有資料好。
            Err(TryLockError::Error(error)) => {
                eprintln!("⚠️ 這個磁碟不支援檔案鎖，無法防止其他程式同時收集: {error}");
                return Ok(Some(Turn { _file: file }));
            }
        }
    }
}

/// 讀取所有工具的新記錄，並更新搜尋索引。
///
/// 索引失敗不影響用量，只會印出原因；下次會再試。
pub fn collect(conn: &mut Connection, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let Some(_turn) = wait_turn(conn, stop)? else {
        return Ok(());
    };
    // 拿到鎖之後才更新結構，兩個程式同時第一次開啟時不會互相搶。
    db::init_db(conn)?;
    db::sync_usage_logs_with_cancel(conn, stop)?;
    if !stop() {
        if let Err(error) = session_search::sync_search_index_with_cancel(conn, stop) {
            eprintln!("⚠️ 搜尋索引更新失敗: {error}");
        }
    }
    Ok(())
}

/// 看板把自己的位址寫在資料庫旁邊。
fn address_file(folder: &Path) -> PathBuf {
    folder.join(".server.url")
}

/// 看板開始提供服務時呼叫。寫不進去時，桌面程式會改用預設的位址。
pub fn announce(address: SocketAddr) {
    let host = if address.ip().is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        address.ip()
    };
    let address = SocketAddr::new(host, address.port());
    let path = address_file(&db::get_insights_dir());
    if let Err(error) = std::fs::write(&path, address.to_string()) {
        eprintln!("⚠️ 無法記錄看板的位址 {}: {error}", path.display());
    }
}

pub fn leave() {
    let _ = std::fs::remove_file(address_file(&db::get_insights_dir()));
}

/// 正在使用這個資料夾的看板。只連這台電腦的位址，不可能連到別台。
///
/// 看板不正常結束時會留下這兩個檔案，PID 也可能已經是別的程式，所以還要問過對方。
fn dashboard(folder: &Path) -> Option<SocketAddr> {
    let pid = std::fs::read_to_string(folder.join(".server.pid")).ok()?;
    let pid = pid.trim().parse::<u32>().ok()?;
    if pid == std::process::id() || !crate::updater::is_process_alive(pid) {
        return None;
    }
    let written = std::fs::read_to_string(address_file(folder)).ok();
    let address = written.and_then(|text| text.trim().parse::<SocketAddr>().ok());
    // v1.14.1 以前的看板不會寫下位址。
    let address = address.unwrap_or(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 3003));
    let mine = address.ip().is_loopback() && serves(address, folder, pid);
    mine.then_some(address)
}

/// 這個位址是不是正在使用 `folder` 的看板。沒有很快回答就當成不是。
fn serves(address: SocketAddr, folder: &Path, pid: u32) -> bool {
    let Ok(version) = get(address, "/api/version", Duration::from_secs(3)) else {
        return false;
    };
    match version["data_dir"].as_str() {
        Some(theirs) => is_same_folder(Path::new(theirs), folder),
        // v1.14.1 以前的看板沒有說明資料夾，要確定資料夾裡的 PID 真的是看板。PID 被別的程式
        // 用掉時，回答的可能是另一個資料夾的看板。
        None => version["version"].is_string() && crate::updater::is_dashboard_program(pid),
    }
}

fn is_same_folder(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    real(a) == real(b)
}

/// 桌面程式的「立即同步」。看板開著時請它做，否則自己收集，兩邊不會同時動手。
pub fn collect_now(database: &Path) -> Result<(), String> {
    let folder = database.parent().unwrap_or(Path::new("."));
    if let Some(address) = dashboard(folder) {
        return ask(address);
    }
    collect(&mut db::open_database(database)?, &|| false)
}

/// 請看板同步，等到做完。用量很多時可能要好幾分鐘。
fn ask(address: SocketAddr) -> Result<(), String> {
    get(address, "/api/all/sync", Duration::from_secs(30 * 60)).map(|_| ())
}

/// 向看板讀取一小段 JSON，整個過程最多等 `limit`。
fn get(address: SocketAddr, path: &str, limit: Duration) -> Result<serde_json::Value, String> {
    let describe = |error: std::io::Error| format!("看板沒有回應: {error}");
    let mut stream = TcpStream::connect_timeout(&address, limit.min(Duration::from_secs(5)))
        .map_err(describe)?;
    let until = Instant::now() + limit;
    stream.set_write_timeout(Some(limit)).map_err(describe)?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(describe)?;
    let mut answer = Vec::new();
    // 回應只有一小段 JSON。
    const LARGEST: usize = 64 * 1024;
    let mut part = [0; 4096];
    while answer.len() < LARGEST {
        // 對方一次只回一點點時，每次讀取都不會逾時，所以要看全部用了多久。
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(describe(std::io::ErrorKind::TimedOut.into()));
        }
        stream.set_read_timeout(Some(left)).map_err(describe)?;
        match stream.read(&mut part).map_err(describe)? {
            0 => break,
            length => answer.extend_from_slice(&part[..length]),
        }
    }
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.split_whitespace().nth(1).unwrap_or_default();
    let body = answer.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    let body = serde_json::from_str::<serde_json::Value>(body).unwrap_or_default();
    if status == "200" {
        return Ok(body);
    }
    let reason = body["message"].as_str();
    Err(reason.map_or_else(|| format!("看板回應 {status}"), str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_program_collects_at_a_time() {
        let root = std::env::temp_dir().join(format!("collect-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let open = || Connection::open(root.join("usage.db")).unwrap();
        let first = wait_turn(&open(), &|| false).unwrap().unwrap();
        assert!(wait_turn(&open(), &|| true).unwrap().is_none());
        drop(first);
        assert!(wait_turn(&open(), &|| true).unwrap().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 假的看板，依序回應每一次連線。
    fn dashboard_that_says(answers: Vec<String>) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let asked = std::thread::spawn(move || {
            let mut asked = String::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                let length = stream.read(&mut request).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
                asked.push_str(&String::from_utf8_lossy(&request[..length]));
            }
            asked
        });
        (address, asked)
    }

    #[cfg(unix)]
    fn version(folder: Option<&Path>) -> String {
        let body = serde_json::json!({"version": "1.0.0", "data_dir": folder});
        format!("HTTP/1.1 200 OK\r\n\r\n{body}")
    }

    fn new_folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    #[cfg(unix)]
    fn an_open_dashboard_does_the_collecting() {
        let root = new_folder("collect-ask");
        // 用上層程式代表還開著的看板。
        let parent = std::os::unix::process::parent_id();
        std::fs::write(root.join(".server.pid"), parent.to_string()).unwrap();
        let done = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}".to_string();
        let (address, asked) = dashboard_that_says(vec![version(Some(&root)), done]);
        std::fs::write(address_file(&root), address.to_string()).unwrap();
        collect_now(&root.join("usage.db")).unwrap();
        let request = asked.join().unwrap();
        assert!(request.contains("GET /api/all/sync HTTP/1.1\r\n"));
        assert!(request.contains(&format!("Host: {address}\r\n")));
        // 看板開著時，不可以自己動資料庫。
        assert!(!root.join("usage.db").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_dashboard_that_is_gone_or_belongs_elsewhere_is_not_asked() {
        let root = new_folder("collect-gone");
        assert_eq!(dashboard(&root), None);
        std::fs::write(root.join(".server.pid"), "4194304999").unwrap();
        assert_eq!(dashboard(&root), None);
        #[cfg(unix)]
        {
            let parent = std::os::unix::process::parent_id();
            std::fs::write(root.join(".server.pid"), parent.to_string()).unwrap();
            let at = |address: &str| {
                std::fs::write(address_file(&root), address).unwrap();
                dashboard(&root)
            };
            assert_eq!(at("192.168.1.9:3003"), None, "只能連這台電腦");
            // 看板已經結束，PID 被別的程式用掉。
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = free.local_addr().unwrap().to_string();
            drop(free);
            assert_eq!(at(&address), None);
            // 別的資料夾的看板、不是看板的程式，以及這個資料夾的看板。
            let other = new_folder("collect-other");
            let not_found = "HTTP/1.1 404 Not Found\r\n\r\n".to_string();
            for (answer, is_mine) in [
                (version(Some(&other)), false),
                (not_found, false),
                ("HTTP/1.1 200 OK\r\n\r\nhello".to_string(), false),
                // 舊版看板沒有說明資料夾，而這個 PID 不是看板。
                (version(None), false),
                (version(Some(&root)), true),
            ] {
                let (address, asked) = dashboard_that_says(vec![answer.clone()]);
                let found = at(&address.to_string());
                assert_eq!(found, is_mine.then_some(address), "{answer}");
                asked.join().unwrap();
            }
            std::fs::remove_dir_all(other).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_dashboard_that_never_answers_does_not_hold_things_up() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let started = std::time::Instant::now();
        assert!(get(address, "/api/version", Duration::from_millis(200)).is_err());
        assert!(started.elapsed() < Duration::from_secs(3));

        // 一次只回一個字，也不能一直等下去。
        let slow = std::thread::spawn(move || {
            // 第一個是上面那次連線。
            let _first = listener.accept().unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            while stream.write_all(b"H").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = Instant::now();
        assert!(get(address, "/api/version", Duration::from_millis(400)).is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
        slow.join().unwrap();

        let failed =
            "HTTP/1.1 500 Internal Server Error\r\n\r\n{\"message\": \"同步失敗: 磁碟滿了\"}";
        let (address, asked) = dashboard_that_says(vec![failed.to_string()]);
        assert_eq!(ask(address), Err("同步失敗: 磁碟滿了".to_string()));
        asked.join().unwrap();
    }
}
