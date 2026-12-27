//! 用真正的執行檔跑兩台「電腦」：各有獨立的家目錄、資料庫和看板，只共用一個資料夾。

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DATE: &str = "2026-09-11";
const TOOLS: [&str; 10] = [
    "antigravity",
    "copilot",
    "codex",
    "claude",
    "cursor",
    "grok",
    "pi",
    "omp",
    "muse",
    "mcode",
];

struct Computer {
    home: PathBuf,
    url: String,
    server: Child,
    client: reqwest::Client,
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 只看得到指定家目錄的執行檔，不會讀到這台機器上真正的紀錄。
fn isolated_command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_token-usage-insights"));
    command
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("appdata"))
        .env("LOCALAPPDATA", home.join("localappdata"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("INSIGHTS_DIR", home.join("insights"))
        .env("CURSOR_STATE_DB", home.join("cursor/state.vscdb"))
        .env(
            "MCODE_STATE_DB",
            home.join("mcode/sqlite/runtime-state.sqlite"),
        )
        .env("COPILOT_APP_DIR", home.join("copilot"))
        .env("TOKEN_USAGE_INSIGHTS_AUTO_UPDATE", "false")
        .stdin(Stdio::null());
    #[cfg(windows)]
    command.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    for tool in TOOLS {
        command.env(format!("{}_DIR", tool.to_uppercase()), home.join(tool));
    }
    command
}

fn write_jsonl(path: &Path, entries: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let content: String = entries.iter().map(|entry| format!("{entry}\n")).collect();
    fs::write(path, content).unwrap();
}

fn codex_session(home: &Path, session: &str, totals: &[u64]) {
    let mut lines = vec![
        json!({"timestamp":format!("{DATE}T10:00:00Z"),"type":"session_meta","payload":{"id":session,"originator":"codex_cli_rs","source":"cli","cwd":"/SECRET-PROJECT/app"}}),
    ];
    for (index, total) in totals.iter().enumerate() {
        // 專案用第一句提示詞當標題，所以第一句會同步；之後的內容都不可以離開這台電腦。
        let prompt = match index {
            0 => format!("標題 {session}"),
            _ => "SECRET-LATER-PROMPT".to_string(),
        };
        lines.push(json!({"timestamp":format!("{DATE}T10:{index:02}:01Z"),"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":prompt}]}}));
        lines.push(json!({"timestamp":format!("{DATE}T10:{index:02}:01Z"),"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"SECRET-REPLY"}]}}));
        lines.push(json!({"timestamp":format!("{DATE}T10:{index:02}:02Z"),"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":total,"cached_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":total}}}}));
    }
    let path = home.join(format!(
        "codex/sessions/rollout-{DATE}T10-00-00-{session}.jsonl"
    ));
    write_jsonl(&path, &lines);
}

impl Computer {
    async fn start(home: PathBuf) -> Self {
        fs::create_dir_all(home.join("insights")).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let server = isolated_command(&home)
            .env("HOST", "127.0.0.1")
            .env("PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::from(
                fs::File::create(home.join("server.log")).unwrap(),
            ))
            .spawn()
            .unwrap();
        Self {
            home,
            url: format!("http://127.0.0.1:{port}"),
            server,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap(),
        }
    }

    async fn get(&self, path: &str) -> Option<(u16, Value)> {
        let response = self
            .client
            .get(format!("{}{path}", self.url))
            .send()
            .await
            .ok()?;
        let status = response.status().as_u16();
        Some((status, response.json().await.ok()?))
    }

    async fn total(&self, path: &str) -> u64 {
        let (status, body) = self.get(path).await.unwrap();
        assert_eq!(status, 200, "{path}: {body}");
        body["summary"]["total_tokens"].as_u64().unwrap()
    }

    async fn wait_for_local_total(&self, expected: u64) {
        let path = format!("/api/all/usage/{DATE}?device=local");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let total = self
                .get(&path)
                .await
                .and_then(|(_, body)| body["summary"]["total_tokens"].as_u64());
            if total == Some(expected) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected {expected}, got {total:?}: {}",
                fs::read_to_string(self.home.join("server.log")).unwrap()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn sync(&self, args: &[&str]) -> String {
        let output = isolated_command(&self.home)
            .arg("sync")
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{args:?}: {text}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        text
    }
}

fn published_text(folder: &Path) -> String {
    use std::io::Read;
    let mut text = String::new();
    for device in fs::read_dir(folder.join("token-usage-insights/v1/devices")).unwrap() {
        for file in fs::read_dir(device.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            let mut reader = fs::File::open(&path).unwrap();
            if path.extension().is_some_and(|extension| extension == "gz") {
                flate2::read::GzDecoder::new(reader)
                    .read_to_string(&mut text)
                    .unwrap();
            } else {
                reader.read_to_string(&mut text).unwrap();
            }
        }
    }
    text
}

#[tokio::test]
async fn two_computers_exchange_usage_through_a_shared_folder() {
    let root = TempRoot(std::env::temp_dir().join(format!(
            "insights-device-sync-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    let folder = root.0.join("shared");
    fs::create_dir_all(&folder).unwrap();
    let folder_arg = folder.to_str().unwrap();
    codex_session(&root.0.join("a"), "session-a", &[100]);
    codex_session(&root.0.join("b"), "session-b", &[40]);
    let a = Computer::start(root.0.join("a")).await;
    let b = Computer::start(root.0.join("b")).await;
    a.wait_for_local_total(100).await;
    b.wait_for_local_total(40).await;

    // 還沒同步時，畫面不應該出現任何電腦篩選。
    assert_eq!(
        a.get("/api/devices").await.unwrap().1,
        json!({"devices": []})
    );

    a.sync(&["rename", "實驗室 Windows"]);
    b.sync(&["rename", "MacBook"]);
    a.sync(&["publish", "--dir", folder_arg]);
    b.sync(&["publish", "--dir", folder_arg]);
    a.sync(&["pull", "--dir", folder_arg]);
    b.sync(&["pull", "--dir", folder_arg]);

    let (_, listed) = a.get("/api/devices").await.unwrap();
    let devices = listed["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0]["name"], "實驗室 Windows");
    assert_eq!(devices[0]["is_local"], true);
    assert_eq!(devices[1]["name"], "MacBook");
    let a_id = devices[0]["id"].as_str().unwrap();
    let b_id = devices[1]["id"].as_str().unwrap();

    // 日、月、年、區間的全部、本機與單一電腦都要對得上。
    for period in [
        format!("usage/{DATE}"),
        "monthly/2026-09".to_string(),
        "yearly/2026".to_string(),
        "range/2026-09-01/2026-09-30".to_string(),
    ] {
        let path = format!("/api/all/{period}");
        assert_eq!(a.total(&path).await, 140, "{period}");
        assert_eq!(b.total(&path).await, 140, "{period}");
        assert_eq!(a.total(&format!("{path}?device=local")).await, 100);
        assert_eq!(a.total(&format!("{path}?device={a_id}")).await, 100);
        assert_eq!(a.total(&format!("{path}?device={b_id}")).await, 40);

        let (_, body) = a.get(&path).await.unwrap();
        let subtotals: Vec<(Option<&str>, u64)> = body["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|device| {
                (
                    device["device_id"].as_str(),
                    device["total_tokens"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(subtotals, [(None, 100), (Some(b_id), 40)], "{period}");
    }
    for (path, key, expected) in [
        ("dates", "dates", DATE),
        ("months", "months", "2026-09"),
        ("years", "years", "2026"),
    ] {
        let (_, body) = a
            .get(&format!("/api/codex/{path}?device={b_id}"))
            .await
            .unwrap();
        assert_eq!(body[key], json!([expected]));
    }
    let (status, _) = a
        .get(&format!("/api/all/usage/{DATE}?device=../x"))
        .await
        .unwrap();
    assert_eq!(status, 400);

    // 別台的 Session 看得到標題與來源，對話內容則提示要去哪一台看。
    let (_, day) = a.get(&format!("/api/all/usage/{DATE}")).await.unwrap();
    let remote = day["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["device_id"] == b_id)
        .unwrap();
    assert_eq!(remote["session_id"], "session-b");
    assert_eq!(remote["session_name"], "標題 session-b");
    assert_eq!(remote["cwd"], "[MacBook]");
    let key = remote["source_dir_key"].as_str().unwrap();
    let (status, body) = a
        .get(&format!(
            "/api/codex/session/session-b?source_dir_key={key}"
        ))
        .await
        .unwrap();
    assert_eq!(status, 404);
    assert_eq!(body["reason"], "remote_device");
    assert_eq!(body["device_name"], "MacBook");
    let (_, search) = a
        .get(&format!("/api/all/usage/{DATE}/session-search?q=session-"))
        .await
        .unwrap();
    assert_eq!(search["matches"].as_array().unwrap().len(), 1);
    assert_eq!(search["unavailable_sessions"], 1);

    // 匯出維持只含本機資料，別台的資料不會被當成這台的再送出去。
    let (_, export) = a
        .get(&format!("/api/codex/usage/{DATE}/export"))
        .await
        .unwrap();
    assert_eq!(export["records"].as_array().unwrap().len(), 1);
    a.sync(&["publish", "--dir", folder_arg]);
    let text = published_text(&folder);
    assert_eq!(text.matches("\"session-b\"").count(), 1);
    assert!(!text.contains("SECRET"));

    // B 的同一段對話變長：A 重新讀取後要更新，而不是保留舊數字或重複相加。
    codex_session(&b.home, "session-b", &[40, 90]);
    b.wait_for_local_total(90).await;
    b.sync(&["publish", "--dir", folder_arg]);
    assert!(a.sync(&["pull", "--dir", folder_arg]).contains("2026-09"));
    assert_eq!(a.total(&format!("/api/all/usage/{DATE}")).await, 190);
    assert!(a
        .sync(&["pull", "--dir", folder_arg])
        .contains("沒有新資料"));
    assert_eq!(a.total(&format!("/api/all/usage/{DATE}")).await, 190);
    assert!(!published_text(&folder).contains("SECRET"));
}

#[tokio::test]
async fn dashboards_exchange_usage_by_themselves_once_auto_sync_is_on() {
    let root = TempRoot(std::env::temp_dir().join(format!(
        "insights-auto-sync-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    let folder = root.0.join("共用 資料夾");
    fs::create_dir_all(&folder).unwrap();
    let folder_arg = folder.to_str().unwrap();
    codex_session(&root.0.join("a"), "session-a", &[100]);
    codex_session(&root.0.join("b"), "session-b", &[40]);
    let a = Computer::start(root.0.join("a")).await;
    let b = Computer::start(root.0.join("b")).await;
    a.wait_for_local_total(100).await;
    b.wait_for_local_total(40).await;
    assert!(a.sync(&["auto"]).contains("沒有開啟"));

    // 看板已經在執行，開啟後不必重新啟動。先等 B 送出，A 第一次讀取就看得到。
    for computer in [&b, &a] {
        computer.sync(&["auto", "--dir", folder_arg]);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (_, body) = computer.get("/api/devices").await.unwrap();
            let status = &body["auto_sync"];
            assert_eq!(status["error"], Value::Null, "{body}");
            if status["last_success"].is_string() {
                break;
            }
            assert!(Instant::now() < deadline, "{body}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    assert_eq!(a.total(&format!("/api/all/usage/{DATE}")).await, 140);
    assert!(!published_text(&folder).contains("SECRET"));

    // 改名不可以把自動同步關掉。
    a.sync(&["rename", "新名稱"]);
    assert!(a.sync(&["auto"]).contains("共用 資料夾"));
    a.sync(&["auto", "--off"]);
    let (_, body) = a.get("/api/devices").await.unwrap();
    assert_eq!(body.get("auto_sync"), None);
    assert_eq!(body["devices"].as_array().unwrap().len(), 2);
}
