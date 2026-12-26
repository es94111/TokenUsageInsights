use crate::db;
use crate::sync::{self, report::DeviceInfo, DeviceScope};
use axum::{http::StatusCode, response::IntoResponse, Json};
use serde::{Deserialize, Serialize};

/// 報表 API 共用的電腦篩選參數。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct DeviceQuery {
    pub(crate) device: Option<String>,
}

impl DeviceQuery {
    pub(crate) fn scope(&self) -> Result<DeviceScope, String> {
        // 身分檔損壞時仍要能看報表；錯誤會在 sync 指令執行時明確回報。
        let local = sync::device::load().ok().flatten();
        DeviceScope::parse(
            self.device.as_deref(),
            local.as_ref().map(|device| device.id.as_str()),
        )
    }
}

#[derive(Serialize)]
struct DeviceListResponse {
    devices: Vec<DeviceInfo>,
}

/// 列出可篩選的電腦；還沒有其他電腦的資料時回傳空清單。
pub async fn get_devices() -> impl IntoResponse {
    let result = tokio::task::spawn_blocking(|| {
        let conn = db::get_db_conn()?;
        sync::report::list_devices(&conn)
    })
    .await
    .unwrap_or_else(|_| Err("執行緒執行失敗".to_string()));

    match result {
        Ok(devices) => Json(DeviceListResponse { devices }).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": error })),
        )
            .into_response(),
    }
}
