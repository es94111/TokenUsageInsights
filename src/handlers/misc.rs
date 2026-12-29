use axum::{extract::Path, http::StatusCode, response::IntoResponse, Json};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use super::*;
use crate::db::{self, UsageDayExportRecord};

/// 匯出的檔案。
#[derive(Serialize)]
pub struct UsageFile {
    pub version: u8,
    pub assistant: String,
    pub date: String,
    pub exported_at: String,
    pub records: Vec<UsageDayExportRecord>,
}

#[derive(Serialize)]
pub struct AppVersionResponse {
    pub version: &'static str,
    pub build_date: &'static str,
    pub syncing: bool,
    pub initial_sync_completed: bool,
    pub data_revision: u64,
    /// 桌面程式用它確認這是不是同一個資料夾的看板。
    pub data_dir: String,
}

pub async fn get_app_version() -> Json<AppVersionResponse> {
    let sync_status = db::get_sync_runtime_status();
    Json(AppVersionResponse {
        version: crate::APP_VERSION,
        build_date: crate::APP_BUILD_DATE,
        syncing: sync_status.syncing,
        initial_sync_completed: sync_status.initial_sync_completed,
        data_revision: sync_status.data_revision,
        data_dir: db::get_insights_dir().to_string_lossy().into_owned(),
    })
}

#[derive(Clone, Deserialize)]
pub struct UsageDayImportRequest {
    #[serde(default)]
    pub assistant: Option<String>,
    #[serde(default)]
    pub confirmed_assistant: Option<String>,
    #[serde(default)]
    pub source_file_name: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub records: Vec<UsageDayExportRecord>,
}

/// API 7: 官方價格、自訂價格與更新狀態
pub async fn get_pricing(Path(assistant): Path<String>) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant_scope(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }

    match tokio::task::spawn_blocking(crate::pricing::price_table).await {
        Ok(table) => Json(table).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "執行緒執行失敗" })),
        )
            .into_response(),
    }
}

/// API 8: 手動觸發日誌增量同步
pub async fn trigger_manual_sync(Path(assistant): Path<String>) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant_scope(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }

    let sync_res = tokio::task::spawn_blocking(|| {
        let mut conn = db::get_db_conn()?;
        crate::collect::collect(&mut conn, &|| false)
    })
    .await;

    match sync_res {
        Ok(Ok(_)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "status": "success", "message": "手動增量同步已成功完成！" })),
        )
            .into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "status": "error", "message": format!("同步失敗: {}", e) })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "status": "error", "message": "執行緒執行失敗" })),
        )
            .into_response(),
    }
}

/// API: 獲取 Codex 的 rate limit 資料
pub async fn get_rate_limit(Path(assistant): Path<String>) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }

    if assistant != "codex" {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Only codex is supported" })),
        )
            .into_response();
    }

    let res = tokio::task::spawn_blocking(db::get_latest_codex_rate_limit)
        .await
        .unwrap();

    match res {
        Some(val) => (StatusCode::OK, Json(val)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "No rate limit data found" })),
        )
            .into_response(),
    }
}

fn is_valid_date(date: &str) -> bool {
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 {
        return false;
    }

    let year: i32 = match parts[0].parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    let month: i32 = match parts[1].parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    let day: i32 = match parts[2].parse() {
        Ok(v) => v,
        Err(_) => return false,
    };

    year > 0 && (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn is_valid_period(period: &str) -> bool {
    match period.len() {
        4 => period.parse::<i32>().is_ok_and(|year| year > 0),
        7 => {
            let Some((year, month)) = period.split_once('-') else {
                return false;
            };
            year.parse::<i32>().is_ok_and(|year| year > 0)
                && month
                    .parse::<i32>()
                    .is_ok_and(|month| (1..=12).contains(&month))
        }
        10 => is_valid_date(period),
        _ => false,
    }
}

fn validate_import_assistant(
    route_assistant: &str,
    payload_assistant: Option<&str>,
    confirmed_assistant: Option<&str>,
) -> Result<Option<String>, String> {
    let confirmed_assistant = confirmed_assistant
        .map(normalize_assistant_name)
        .filter(|assistant| is_supported_assistant(assistant))
        .ok_or_else(|| "匯入前必須明確確認目標助理類型".to_string())?;
    if confirmed_assistant != route_assistant {
        return Err(format!(
            "已確認的目標助理 {confirmed_assistant} 與 API 路徑 {route_assistant} 不一致"
        ));
    }

    let Some(payload_assistant) = payload_assistant else {
        return Ok(None);
    };
    if payload_assistant.trim().is_empty() {
        return Err("匯入檔案的 assistant 欄位不可為空".to_string());
    }
    let payload_assistant = normalize_assistant_name(payload_assistant);
    if !is_supported_assistant(&payload_assistant) {
        return Err(format!("匯入檔案包含不支援的助理類型：{payload_assistant}"));
    }
    if payload_assistant != route_assistant {
        return Err(format!(
            "匯入檔案屬於 {payload_assistant}，不得匯入至 {route_assistant}"
        ));
    }
    Ok(Some(payload_assistant))
}

pub async fn export_usage_day(
    Path((assistant, date)): Path<(String, String)>,
) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }

    if !is_valid_period(&date) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "資料範圍格式不正確，請使用 YYYY、YYYY-MM 或 YYYY-MM-DD" })),
        )
            .into_response();
    }

    let assistant_clone = assistant.clone();
    let date_clone = date.clone();
    let export_res = tokio::task::spawn_blocking(move || {
        let conn = db::get_db_conn()?;
        export_usage(&conn, &assistant_clone, &date_clone)
    })
    .await
    .unwrap_or_else(|_| Err("導出任務執行失敗".to_string()));

    match export_res {
        Ok(Some(file)) => (StatusCode::OK, Json(file)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "指定資料範圍沒有可匯出的使用紀錄" })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err })),
        )
            .into_response(),
    }
}

/// 這台電腦某一天、某個月或某一年的用量；沒有資料時是 `None`。
pub fn export_usage(
    conn: &rusqlite::Connection,
    assistant: &str,
    period: &str,
) -> Result<Option<UsageFile>, String> {
    let records = db::export_usage_period_entries(conn, assistant, period)?;
    Ok((!records.is_empty()).then(|| UsageFile {
        version: 1,
        assistant: assistant.to_string(),
        date: period.to_string(),
        exported_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        records,
    }))
}

/// 匯入的結果；檔案內容有問題時是 `Err(Rejected)`。
pub enum ImportError {
    Rejected(String),
    Failed(String),
}

impl ImportError {
    pub fn message(&self) -> &str {
        match self {
            Self::Rejected(message) | Self::Failed(message) => message,
        }
    }
}

/// 把檔案裡的用量加進資料庫。`confirmed_assistant` 要和檔案標示的來源相同。
pub fn import_usage(
    conn: &mut rusqlite::Connection,
    assistant: &str,
    fallback_date: &str,
    payload: UsageDayImportRequest,
) -> Result<db::UsageDayImportSummary, ImportError> {
    let source_assistant = validate_import_assistant(
        assistant,
        payload.assistant.as_deref(),
        payload.confirmed_assistant.as_deref(),
    )
    .map_err(ImportError::Rejected)?;
    if payload.records.is_empty() {
        return Err(ImportError::Rejected("匯入資料為空".to_string()));
    }
    let date = payload.date.filter(|value| !value.trim().is_empty());
    let metadata = db::UsageImportMetadata {
        source_assistant,
        source_file_name: payload.source_file_name,
    };
    let date = date.unwrap_or_else(|| fallback_date.to_string());
    db::import_usage_day_entries(conn, assistant, &date, payload.records, metadata).map_err(
        |error| {
            if error.contains("日期") || error.contains("無效") {
                ImportError::Rejected(error)
            } else {
                ImportError::Failed(error)
            }
        },
    )
}

pub async fn import_usage_day(
    Path((assistant, date)): Path<(String, String)>,
    Json(payload): Json<UsageDayImportRequest>,
) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }

    let import_res = tokio::task::spawn_blocking(move || {
        let mut conn = db::get_db_conn().map_err(ImportError::Failed)?;
        import_usage(&mut conn, &assistant, &date, payload)
    })
    .await
    .unwrap_or_else(|_| Err(ImportError::Failed("匯入任務執行失敗".to_string())));

    match import_res {
        Ok(summary) => (StatusCode::OK, Json(summary)).into_response(),
        Err(err) => {
            let status = match err {
                ImportError::Rejected(_) => StatusCode::BAD_REQUEST,
                ImportError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            let error = err.message();
            (status, Json(serde_json::json!({ "error": error }))).into_response()
        }
    }
}

pub async fn get_usage_import_batches(Path(assistant): Path<String>) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }

    let result = tokio::task::spawn_blocking(move || {
        let conn = db::get_db_conn()?;
        db::list_usage_import_batches(&conn, &assistant, 50)
    })
    .await
    .unwrap_or_else(|_| Err("匯入紀錄查詢任務執行失敗".to_string()));

    match result {
        Ok(batches) => (StatusCode::OK, Json(batches)).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": error })),
        )
            .into_response(),
    }
}

pub async fn rollback_usage_import_batch(
    Path((assistant, batch_id)): Path<(String, String)>,
) -> impl IntoResponse {
    let assistant = normalize_assistant_name(&assistant);
    if !is_supported_assistant(&assistant) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "不支援的助理類型" })),
        )
            .into_response();
    }
    if batch_id.is_empty()
        || batch_id.len() > 128
        || !batch_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "匯入批次 ID 格式不正確" })),
        )
            .into_response();
    }

    let result = tokio::task::spawn_blocking(move || {
        let mut conn = db::get_db_conn()?;
        db::rollback_usage_import_batch(&mut conn, &assistant, &batch_id)
    })
    .await
    .unwrap_or_else(|_| Err("撤銷匯入任務執行失敗".to_string()));

    match result {
        Ok(summary) => (StatusCode::OK, Json(summary)).into_response(),
        Err(error) => {
            let status = if error.contains("找不到") {
                StatusCode::NOT_FOUND
            } else if error.contains("已撤銷") {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (status, Json(serde_json::json!({ "error": error }))).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::Json;

    use super::{get_app_version, is_valid_period, validate_import_assistant};

    #[tokio::test]
    async fn app_version_uses_cargo_package_version() {
        let Json(response) = get_app_version().await;

        assert_eq!(response.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(response.build_date, crate::APP_BUILD_DATE);
    }

    #[test]
    fn export_period_accepts_day_month_and_year() {
        assert!(is_valid_period("2026-08-01"));
        assert!(is_valid_period("2026-08"));
        assert!(is_valid_period("2026"));
        assert!(!is_valid_period("2026-13"));
        assert!(!is_valid_period("all"));
    }

    #[test]
    fn import_requires_explicit_matching_target_confirmation() {
        let missing = validate_import_assistant("codex", Some("codex"), None).unwrap_err();
        assert_eq!(missing, "匯入前必須明確確認目標助理類型");

        let mismatch =
            validate_import_assistant("codex", Some("codex"), Some("copilot")).unwrap_err();
        assert!(mismatch.contains("與 API 路徑 codex 不一致"));
    }

    #[test]
    fn import_rejects_payload_assistant_mismatch() {
        let error = validate_import_assistant("antigravity", Some("codex"), Some("antigravity"))
            .unwrap_err();
        assert_eq!(error, "匯入檔案屬於 codex，不得匯入至 antigravity");
    }

    #[test]
    fn import_accepts_matching_alias_and_legacy_payload_without_assistant() {
        assert_eq!(
            validate_import_assistant("claude", Some("claude-code"), Some("claude")).unwrap(),
            Some("claude".to_string())
        );
        assert_eq!(
            validate_import_assistant("cursor", None, Some("cursor")).unwrap(),
            None
        );
    }
}
