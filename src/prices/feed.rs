//! 每天下載一次價格檔，保存在資料目錄。
//!
//! 價格檔由本專案的 GitHub Actions 核對後發布，所有電腦讀取同一份。下載失敗或內容
//! 有問題時繼續使用原本的價格。下載的內容只會當成資料解析，不能指定網址或路徑。

use super::{PriceBook, CURRENT};
use crate::prices::matcher::PriceIndex;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const URL: &str = "https://raw.githubusercontent.com/es94111/TokenUsageInsights/prices/v1.json";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const UPDATE_EVERY: chrono::Duration = chrono::Duration::hours(24);
const RETRY_AFTER: chrono::Duration = chrono::Duration::hours(1);

/// 保存在資料目錄的狀態。遺失只代表需要重新下載。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct FeedStatus {
    pub last_success: Option<DateTime<Utc>>,
    pub last_attempt: Option<DateTime<Utc>>,
    pub error: Option<String>,
    etag: Option<String>,
}

static STATUS: Mutex<Option<FeedStatus>> = Mutex::new(None);

fn directory() -> PathBuf {
    crate::db::get_insights_dir().join("prices")
}

pub fn status() -> FeedStatus {
    let mut status = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    status
        .get_or_insert_with(|| load_status(&directory()))
        .clone()
}

/// 桌面程式自己不下載，要讀看板寫下的狀態。
pub fn reload_status() {
    let saved = load_status(&directory());
    *STATUS.lock().unwrap_or_else(PoisonError::into_inner) = Some(saved);
}

fn load_status(dir: &Path) -> FeedStatus {
    fs::read(dir.join("status.json"))
        .ok()
        .and_then(|content| serde_json::from_slice(&content).ok())
        .unwrap_or_default()
}

/// 看板存了新的價格檔時才重新讀取，可以經常呼叫。
pub fn reload() {
    static SEEN: Mutex<Option<std::time::SystemTime>> = Mutex::new(None);
    let saved = fs::metadata(directory().join("v1.json")).and_then(|file| file.modified());
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Ok(saved) = saved {
        if seen.replace(saved) != Some(saved) {
            load_saved();
        }
    }
}

/// 套用上次下載的價格。比程式內附的版本舊、或檔案損壞時不使用。
pub fn load_saved() {
    if let Ok(content) = fs::read(directory().join("v1.json")) {
        if let Err(error) = PriceBook::parse(&content).and_then(use_if_newer) {
            eprintln!("⚠️ 無法使用已下載的價格，改用程式內附的價格: {error}");
        }
    }
}

/// 回傳這份檔案是不是至少和使用中的一樣新；較舊的不可以蓋掉磁碟上的檔案。
///
/// 價格沒有變動時版本號不變，但每天的核對時間會更新。畫面上的核對時間與哪些預告已經成為歷史
/// 都看它，所以同一版較新的核對結果也要採用。
fn use_if_newer(book: PriceBook) -> Result<bool, String> {
    let mut current = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
    accept(current.book(), &book)?;
    let age = |book: &PriceBook| (book.revision, book.generated_at);
    let using = age(current.book());
    let is_current = age(&book) >= using;
    if age(&book) > using {
        *current = Arc::new(PriceIndex::new(book));
    }
    Ok(is_current)
}

/// 已經生效的價格不可以被改寫或消失，否則過去的費用會跟著變。
///
/// 只有價格檔產生時就已生效的才算。之後才到期的是預告，供應商可能延後或取消，而且使用中的
/// 檔案可能是幾個月前隨程式內附的，不知道後來有沒有成真。
///
/// 發布端已經保證這件事；這裡再檢查一次，檔案被竄改或換回舊版時才不會套用。
fn accept(current: &PriceBook, new: &PriceBook) -> Result<(), String> {
    if new.revision < current.revision {
        return Ok(()); // 剛更新程式，內附的價格比上次下載的新。
    }
    for (key, known) in &current.models {
        let Some(offered) = new.models.get(key) else {
            return Err(format!("新的價格檔缺少 {key}"));
        };
        let settled = (known.periods.iter())
            .take_while(|period| period.from.is_none_or(|from| from <= current.generated_at));
        let mut kept = offered.periods.iter();
        let is_kept = |period: &super::Period| {
            (kept.next()).is_some_and(|new| new.from == period.from && new.rates == period.rates)
        };
        if !settled.into_iter().all(is_kept) {
            return Err(format!("新的價格檔改寫了 {key} 的歷史價格"));
        }
    }
    Ok(())
}

/// 在背景定期更新，直到程式結束。
pub fn spawn() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async {
        loop {
            let status = status();
            let wait = match status.error {
                Some(_) => RETRY_AFTER,
                None => UPDATE_EVERY,
            };
            if status
                .last_attempt
                .is_none_or(|last| (Utc::now() - last).abs() >= wait)
            {
                let _ = update().await;
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    })
}

/// 立即更新一次。回傳更新後的狀態，失敗原因也記錄在狀態裡。
pub async fn update() -> FeedStatus {
    let previous = status();
    let result = download(URL, previous.etag.as_deref()).await;
    let next = tokio::task::spawn_blocking(move || save(&directory(), previous, result))
        .await
        .unwrap_or_default();
    if let Some(error) = &next.error {
        eprintln!("⚠️ 價格更新失敗，繼續使用原本的價格: {error}");
    }
    *STATUS.lock().unwrap_or_else(PoisonError::into_inner) = Some(next.clone());
    next
}

enum Download {
    NotModified,
    New {
        content: Vec<u8>,
        etag: Option<String>,
    },
}

fn save(dir: &Path, previous: FeedStatus, result: Result<Download, String>) -> FeedStatus {
    let now = Some(Utc::now());
    let saved = result.and_then(|download| match download {
        Download::NotModified => Ok(previous.etag.clone()),
        Download::New { content, etag } => {
            if use_if_newer(PriceBook::parse(&content)?)? {
                fs::create_dir_all(dir).map_err(|error| error.to_string())?;
                crate::sync::folder::write_atomically(&dir.join("v1.json"), &content)?;
            }
            Ok(etag)
        }
    });
    let status = match saved {
        Ok(etag) => FeedStatus {
            last_success: now,
            last_attempt: now,
            error: None,
            etag,
        },
        Err(error) => FeedStatus {
            last_attempt: now,
            error: Some(error),
            ..previous
        },
    };
    let _ = fs::create_dir_all(dir);
    if let Ok(content) = serde_json::to_vec(&status) {
        let _ = crate::sync::folder::write_atomically(&dir.join("status.json"), &content);
    }
    status
}

/// 永遠下載同一個完整檔案，不會透露使用了哪些模型。
async fn download(url: &str, etag: Option<&str>) -> Result<Download, String> {
    let describe = |error: reqwest::Error| {
        if error.is_timeout() {
            "連線逾時".to_string()
        } else {
            format!("無法連線: {}", error.without_url())
        }
    };
    let client = reqwest::Client::builder()
        .https_only(cfg!(not(test)))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .user_agent("TokenUsageInsights")
        .build()
        .map_err(describe)?;
    let mut request = client.get(url);
    if let Some(etag) = etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let mut response = request.send().await.map_err(describe)?;
    match response.status().as_u16() {
        304 if etag.is_some() => return Ok(Download::NotModified),
        200 => {}
        status => return Err(format!("伺服器回應 HTTP {status}")),
    }
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= 200)
        .map(str::to_string);
    let mut content = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(describe)? {
        if content.len() + chunk.len() > MAX_BYTES {
            return Err("價格檔超過大小上限".to_string());
        }
        content.extend_from_slice(&chunk);
    }
    Ok(Download::New { content, etag })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use serde_json::json;

    fn book(revision: u64, periods: serde_json::Value) -> PriceBook {
        serde_json::from_value(json!({
            "schema": 1, "revision": revision, "generated_at": "2026-12-27T00:00:00Z",
            "models": {"openai/gpt-x": {"periods": periods}}, "aliases": {}
        }))
        .unwrap()
    }

    #[test]
    fn history_can_be_extended_but_never_rewritten() {
        let first = json!({"rates": [{"input": 1, "output": 10}]});
        let cut = json!({"from": "2026-12-20T00:00:00Z", "rates": [{"input": 1, "output": 5}]});
        let planned = |output| json!({"from": "2999-01-01T00:00:00Z", "rates": [{"input": 1, "output": output}]});
        let current = book(3, json!([first, cut, planned(8)]));
        let check = |revision, periods| accept(&current, &book(revision, periods));

        assert_eq!(check(4, json!([first, cut, planned(8)])), Ok(()));
        // 還沒生效的公告可以更正或取消。
        assert_eq!(check(4, json!([first, cut, planned(9)])), Ok(()));
        assert_eq!(check(4, json!([first, cut])), Ok(()));
        // 用新價格覆蓋舊價格、刪除歷史，或移除整個模型。
        assert!(check(4, json!([{"rates": [{"input": 1, "output": 5}]}, cut])).is_err());
        assert!(check(4, json!([first])).is_err());
        let mut without = book(4, json!([first]));
        without.models.clear();
        assert!(accept(&current, &without).is_err());
    }

    #[test]
    fn an_announced_change_may_still_move_after_its_date() {
        // 內附檔在 12/27 產生，預告 12/28 改價；供應商後來延到明年或取消。
        let first = json!({"rates": [{"input": 1, "output": 10}]});
        let planned = |from: &str| json!({"from": from, "rates": [{"input": 1, "output": 20}]});
        let bundled = book(2, json!([first, planned("2026-12-28T08:00:00Z")]));
        assert!(Utc::now() > bundled.models["openai/gpt-x"].periods[1].from.unwrap());
        for periods in [
            json!([first, planned("2027-02-01T08:00:00Z")]),
            json!([first]),
        ] {
            assert_eq!(accept(&bundled, &book(3, periods)), Ok(()));
        }
        let rewritten = json!([{"rates": [{"input": 1, "output": 9}]}]);
        assert!(accept(&bundled, &book(3, rewritten)).is_err());
    }

    #[tokio::test]
    async fn downloads_are_conditional_limited_and_never_follow_redirects() {
        let app = axum::Router::new()
            .route(
                "/ok",
                axum::routing::get(|headers: HeaderMap| async move {
                    if headers
                        .get("if-none-match")
                        .is_some_and(|tag| tag == "\"a\"")
                    {
                        return StatusCode::NOT_MODIFIED.into_response();
                    }
                    ([("etag", "\"a\"")], "{}").into_response()
                }),
            )
            .route(
                "/huge",
                axum::routing::get(|| async { vec![b' '; MAX_BYTES + 1] }),
            )
            .route(
                "/moved",
                axum::routing::get(|| async { (StatusCode::FOUND, [("location", "/ok")]) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let first = download(&format!("{base}/ok"), None).await.unwrap();
        assert!(matches!(first, Download::New { etag: Some(tag), .. } if tag == "\"a\""));
        let second = download(&format!("{base}/ok"), Some("\"a\""))
            .await
            .unwrap();
        assert!(matches!(second, Download::NotModified));
        for path in ["huge", "moved", "missing"] {
            let result = download(&format!("{base}/{path}"), None).await;
            assert!(result.is_err(), "{path}");
        }
    }

    #[test]
    fn a_failed_update_keeps_the_last_success_and_the_saved_file() {
        let dir = std::env::temp_dir().join(format!("tui-prices-{}", uuid::Uuid::now_v7()));
        let content = serde_json::to_vec(&PriceBook::bundled()).unwrap();
        let good = Download::New {
            content: content.clone(),
            etag: Some("\"a\"".to_string()),
        };
        let first = save(&dir, FeedStatus::default(), Ok(good));
        assert!(first.error.is_none() && first.last_success.is_some());
        assert_eq!(fs::read(dir.join("v1.json")).unwrap(), content);

        let bad = Download::New {
            content: b"{\"schema\": 1".to_vec(),
            etag: Some("\"b\"".to_string()),
        };
        let second = save(&dir, first.clone(), Ok(bad));
        assert!(second.error.is_some());
        assert_eq!(second.last_success, first.last_success);
        // 沒有套用的內容不可以記下它的 ETag，否則之後都會被當成沒有變更。
        assert_eq!(second.etag, first.etag);
        assert_eq!(fs::read(dir.join("v1.json")).unwrap(), content);
        assert!(load_status(&dir).error.is_some());

        // 較舊的檔案不算失敗，但不可以蓋掉磁碟上的。
        let mut older = PriceBook::bundled();
        older.revision -= 1;
        let older = Download::New {
            content: serde_json::to_vec(&older).unwrap(),
            etag: Some("\"c\"".to_string()),
        };
        let third = save(&dir, second, Ok(older));
        assert!(third.error.is_none());
        assert_eq!(fs::read(dir.join("v1.json")).unwrap(), content);

        // 價格沒有變動時版本相同，仍要採用較新的核對時間；之後不可以再換回較舊的。
        let mut checked = PriceBook::bundled();
        checked.generated_at += chrono::Duration::hours(1);
        let newer = serde_json::to_vec(&checked).unwrap();
        for next in [&newer, &content] {
            let next = Download::New {
                content: next.clone(),
                etag: None,
            };
            assert!(save(&dir, third.clone(), Ok(next)).error.is_none());
            assert_eq!(fs::read(dir.join("v1.json")).unwrap(), newer);
            let using = crate::prices::current().book().generated_at;
            assert_eq!(using, checked.generated_at);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
