//! `sync` 子命令。

use super::folder::{self, PullStatus};
use super::{auto, device, report};
use std::path::PathBuf;

const HELP: &str = "sync usage:
  token-usage-insights sync auto --dir <共用資料夾>
  token-usage-insights sync auto [--off]
  token-usage-insights sync publish --dir <共用資料夾> [--force]
  token-usage-insights sync pull --dir <共用資料夾>
  token-usage-insights sync devices
  token-usage-insights sync rename <電腦名稱>

auto     看板執行時自動 publish 與 pull，設定一次即可；--off 關閉，不加參數則顯示目前設定。
publish  把這台電腦收集的使用量寫到共用資料夾，只會寫自己的檔案。
pull     讀取其他電腦的使用量，看板即可依電腦篩選。
devices  列出這台與其他電腦的名稱和 ID。
rename   設定這台電腦的顯示名稱，下次 publish 後其他電腦會看到新名稱。
--force  資料量明顯變少時仍然發布（例如重灌後）。

會送出：時間、Agent、模型、Token 數、費用、Session ID 與標題。
        多數 Agent 以第一句提示詞的前 100 字當標題，這段文字會出現在共用資料夾。
不送出：其餘對話內容、工作目錄、檔案路徑，以及從其他檔案匯入的使用量。
只發布看板已收錄的資料，不會掃描尚未同步的來源日誌。";

pub(crate) fn run(args: &[String]) -> i32 {
    let wants_help = args.iter().any(|arg| arg == "--help" || arg == "-h");
    let Some(command) = args.first().filter(|_| !wants_help) else {
        println!("{HELP}");
        return 0;
    };
    let result = match command.as_str() {
        "publish" => parse_folder(&args[1..], true).map(|(dir, force)| publish(dir, force)),
        "pull" => parse_folder(&args[1..], false).map(|(dir, _)| pull(dir)),
        "auto" => parse_auto(&args[1..]).map(auto),
        "devices" if args.len() == 1 => Ok(devices()),
        "rename" if args.len() == 2 => Ok(rename(&args[1])),
        "devices" => Err("devices 不接受參數".to_string()),
        "rename" => Err("請提供一個電腦名稱，名稱有空格時用引號包起來".to_string()),
        other => Err(format!("未知的 sync 子命令: {other}")),
    };
    match result {
        Ok(Ok(code)) => code,
        Ok(Err(error)) => {
            eprintln!("❌ {error}");
            1
        }
        Err(error) => {
            eprintln!("{error}\n\n{HELP}");
            2
        }
    }
}

enum Auto {
    Show,
    Off,
    On(PathBuf),
}

fn parse_auto(args: &[String]) -> Result<Auto, String> {
    match args {
        [] => Ok(Auto::Show),
        [flag] if flag == "--off" => Ok(Auto::Off),
        args => parse_folder(args, false).map(|(dir, _)| Auto::On(dir)),
    }
}

fn auto(action: Auto) -> Result<i32, String> {
    match action {
        Auto::Show
            if crate::sync::cloud::config::load(&crate::db::get_insights_dir())?.is_some() =>
        {
            println!("正在使用 S3 同步，請在面板的「多台電腦同步」調整。");
        }
        Auto::Show => match device::load()?.and_then(|device| device.auto_sync_folder) {
            Some(folder) => println!("自動同步已開啟：{}", folder.display()),
            None => println!("自動同步沒有開啟。用 sync auto --dir <共用資料夾> 開啟。"),
        },
        Auto::Off => {
            let folder = crate::db::get_insights_dir();
            if crate::sync::cloud::config::load(&folder)?.is_some() {
                crate::sync::cloud::session::set_paused(&folder, true)?;
            }
            if device::load()?.is_some() {
                device::set_auto_sync_folder(None)?;
            }
            println!("✅ 已關閉自動同步。已經讀取的資料會保留。");
        }
        Auto::On(dir) => {
            if !dir.is_dir() {
                return Err(format!("找不到共用資料夾: {}", dir.display()));
            }
            if crate::sync::cloud::config::load(&crate::db::get_insights_dir())?.is_some() {
                return Err("這台電腦正在使用 S3 同步。請先在面板中斷 S3 連線。".to_string());
            }
            // 背景服務的工作目錄與這裡不同，必須存成絕對路徑。
            let folder = crate::config::absolute_root(&dir);
            device::set_auto_sync_folder(Some(folder.clone()))?;
            println!("✅ 已開啟自動同步：{}", folder.display());
            println!(
                "   看板執行時，每 {} 分鐘送出一次，每 {} 分鐘讀取其他電腦。結果會顯示在側欄。",
                auto::PUBLISH_EVERY.as_secs() / 60,
                auto::PULL_EVERY.as_secs() / 60
            );
        }
    }
    Ok(0)
}

fn parse_folder(args: &[String], accepts_force: bool) -> Result<(PathBuf, bool), String> {
    let mut dir = None;
    let mut force = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => {
                let value = args
                    .next()
                    .filter(|value| !value.trim().is_empty() && !value.starts_with("--"))
                    .ok_or("--dir 需要指定資料夾")?;
                dir = Some(crate::paths::expand_common_prefix(PathBuf::from(value)));
            }
            "--force" if accepts_force => force = true,
            other => return Err(format!("未知參數: {other}")),
        }
    }
    Ok((dir.ok_or("請用 --dir 指定共用資料夾")?, force))
}

/// `init_db` 會刪除並重建唯一索引。看板執行中還在寫入時不可以每次都做，因此只在這個
/// 版本第一次開啟資料庫時執行。
fn open_database() -> Result<rusqlite::Connection, String> {
    let conn = crate::db::get_db_conn()?;
    let ready: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'remote_usage_entries')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("讀取資料庫失敗: {error}"))?;
    if !ready {
        crate::db::init_db(&conn)?;
    }
    Ok(conn)
}

fn publish(dir: PathBuf, force: bool) -> Result<i32, String> {
    let conn = open_database()?;
    let device = device::load_or_create()?;
    let report = folder::publish(&conn, &dir, &device, force)?;
    println!("✅ 已發布「{}」共 {} 筆。", device.name, report.rows);
    if !report.written_months.is_empty() {
        println!("   更新月份：{}", report.written_months.join("、"));
    }
    if !report.removed_months.is_empty() {
        println!(
            "   已移除月份：{}（這台電腦已沒有這些資料）",
            report.removed_months.join("、")
        );
    }
    if report.written_months.is_empty() && report.removed_months.is_empty() {
        println!("   內容沒有變化。");
    }
    Ok(0)
}

fn pull(dir: PathBuf) -> Result<i32, String> {
    let mut conn = open_database()?;
    let local = device::load_or_create()?;
    let reports = folder::pull(&mut conn, &dir, &local.id)?;
    if reports.is_empty() {
        println!("資料夾裡還沒有其他電腦的資料。請先在其他電腦執行 sync publish。");
        return Ok(0);
    }
    let mut code = 0;
    for report in reports {
        let name = &report.name;
        match report.status {
            PullStatus::Updated(months) => {
                println!("✅ 「{name}」已更新：{}", months.join("、"));
            }
            PullStatus::Unchanged => println!("✅ 「{name}」沒有新資料。"),
            PullStatus::Waiting(reason) => {
                println!(
                    "⏳ 「{name}」（{}）先沿用上次的資料：{reason}",
                    report.device_id
                );
                code = 1;
            }
            PullStatus::NeedsUpdate => {
                println!(
                    "⚠️ {} 使用較新的格式，請先更新這台電腦的程式。",
                    report.device_id
                );
                code = 1;
            }
        }
    }
    Ok(code)
}

fn devices() -> Result<i32, String> {
    let conn = open_database()?;
    let devices = report::list_devices(&conn)?;
    if devices.is_empty() {
        match device::load()? {
            Some(local) => println!("{}  {}（這台）", local.id, local.name),
            None => println!("尚未啟用同步。執行 sync publish 後會建立這台電腦的 ID。"),
        }
        return Ok(0);
    }
    for device in devices {
        let note = match device.published_at {
            Some(time) => format!("最後發布 {time}"),
            None => "這台".to_string(),
        };
        println!("{}  {}（{note}）", device.id, device.name);
    }
    Ok(0)
}

fn rename(name: &str) -> Result<i32, String> {
    let device = device::rename(name)?;
    println!("✅ 這台電腦的名稱已改為「{}」。", device.name);
    Ok(0)
}
