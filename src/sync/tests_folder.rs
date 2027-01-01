//! 用兩個獨立資料庫和一個暫存資料夾，模擬兩台電腦交換資料。

use super::device::LocalDevice;
use super::folder::{publish, pull, PullStatus};
use super::store::{self, RemoteDevice, ReplaceError};
use super::{remote_device_id, DeviceScope};
use crate::db::{self, DatedUsageEntry, UsageDayRecordWithAssistant};
use crate::pricing::Pricing;
use crate::reporting::{group_sessions, summarize_session_usage};
use flate2::read::GzDecoder;
use flate2::{write::GzEncoder, Compression};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::io::Write as _;
use std::path::PathBuf;
use uuid::Uuid;

const ID_A: &str = "019b5a00-0000-7000-8000-00000000000a";
const ID_B: &str = "019b5a00-0000-7000-8000-00000000000b";
const ID_C: &str = "019b5a00-0000-7000-8000-00000000000c";

struct Computer {
    conn: Connection,
    device: LocalDevice,
}

struct Row<'a> {
    session: &'a str,
    turn: i64,
    date: &'a str,
    total: i64,
}

impl Computer {
    fn new(id: &str, name: &str) -> Self {
        let conn = Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        let device = LocalDevice {
            id: id.to_string(),
            name: name.to_string(),
            auto_sync_folder: None,
        };
        Self { conn, device }
    }

    fn add(&self, row: Row<'_>) {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO usage_entries (
                    assistant_type, source_kind, timestamp, date, session_id, session_name,
                    turn_no, model, tokens_input, tokens_output, tokens_total,
                    delta_input, delta_output, delta_total
                 ) VALUES ('codex', 'codex-cli', ?1 || 'T10:00:00Z', ?1, ?2, '標題 ' || ?2,
                    ?3, 'gpt-5', ?4, 0, ?4, ?4, 0, ?4)",
                params![row.date, row.session, row.turn, row.total],
            )
            .unwrap();
    }

    fn add_session(&self, session: &str, date: &str, turns: i64, total: i64) {
        for turn in 1..=turns {
            self.add(Row {
                session,
                turn,
                date,
                total,
            });
        }
    }

    fn clear_session(&self, session: &str) {
        self.conn
            .execute(
                "DELETE FROM usage_entries WHERE session_id = ?",
                params![session],
            )
            .unwrap();
    }

    fn publish(&self, folder: &Folder) -> super::folder::PublishReport {
        publish(&self.conn, &folder.0, &self.device, false).unwrap()
    }

    fn pull(&mut self, folder: &Folder) -> Vec<PullStatus> {
        pull(&mut self.conn, &folder.0, &self.device.id)
            .unwrap()
            .into_iter()
            .map(|report| report.status)
            .collect()
    }

    fn day(&self, date: &str, scope: &DeviceScope) -> Vec<UsageDayRecordWithAssistant> {
        db::get_usage_entries_by_date_in_scope(&self.conn, date, "all", scope).unwrap()
    }

    /// 沒有增量、只有累計值的列，例如 Status Line 紀錄。
    fn add_cumulative(&self, session: &str, turn: i64, total: i64) {
        self.add(Row {
            session,
            turn,
            date: "2026-12-01",
            total,
        });
        self.conn
            .execute(
                "UPDATE usage_entries SET delta_input = NULL, delta_output = NULL,
                    delta_total = NULL WHERE session_id = ?1 AND turn_no = ?2",
                params![session, turn],
            )
            .unwrap();
    }

    /// 用報表的彙總程式計算。直接加總資料列會漏掉「只剩累計值」這類錯誤。
    fn total(&self, scope: &DeviceScope) -> u64 {
        let rules = Pricing::load();
        let rows = self.range(scope);
        group_sessions(
            rows.iter()
                .map(|row| (&row.entry, row.assistant_type.as_str())),
        )
        .iter()
        .map(|(identity, entries)| {
            summarize_session_usage(&rules, &identity.assistant_type, entries)
                .usage
                .total_tokens
        })
        .sum()
    }

    fn range(&self, scope: &DeviceScope) -> Vec<DatedUsageEntry> {
        db::get_usage_entries_by_range(&self.conn, "2026-11-01", "2026-12-31", "all", scope)
            .unwrap()
    }

    /// 區間報表上的資料算在哪幾台；`None` 代表正在看的這台。
    fn owners(&self) -> Vec<Option<String>> {
        let mut owners: Vec<Option<String>> = self
            .range(&DeviceScope::All)
            .iter()
            .map(|row| remote_device_id(row.entry.source_dir_key.as_deref()).map(str::to_string))
            .collect();
        owners.sort();
        owners.dedup();
        owners
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("tui-sync-{}", Uuid::now_v7()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn device(&self, id: &str) -> PathBuf {
        self.0.join("token-usage-insights/v1/devices").join(id)
    }

    fn month_files(&self, id: &str) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(self.device(id))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "gz"))
            .collect();
        files.sort();
        files
    }

    fn published_text(&self, id: &str) -> String {
        let mut text = fs::read_to_string(self.device(id).join("manifest.json")).unwrap();
        for path in self.month_files(id) {
            GzDecoder::new(fs::File::open(path).unwrap())
                .read_to_string(&mut text)
                .unwrap();
        }
        text
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn remote(id: &str) -> DeviceScope {
    DeviceScope::Remote(id.to_string())
}

#[test]
fn remote_codex_rollouts_keep_their_order_across_utc_midnight_without_paths() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    for (date, segment) in [("2026-11-30", "a"), ("2026-12-01", "b")] {
        a.conn.execute(
            "INSERT INTO usage_entries (assistant_type, source_kind, session_id, date, timestamp,
             turn_no, usage_identity, transcript_path, delta_input, delta_output, delta_total)
             VALUES ('codex','codex-cli','continued',?1,?1 || 'T00:00:00Z',1,?2,?3,10,2,12)",
            params![date, format!("rollout=rollout-{segment}"), format!("/sample/rollout-{segment}.jsonl")],
        ).unwrap();
    }
    a.publish(&folder);
    b.pull(&folder);
    for scope in [remote(ID_A), DeviceScope::All] {
        let rows = b.range(&scope);
        assert!(rows.iter().all(|r| r.entry.transcript_path.is_none()));
        assert_eq!(
            rows.iter().map(|r| r.entry.turn_no).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(b.total(&scope), 24);
        assert_eq!(b.day("2026-12-01", &scope)[0].record.entry.turn_no, 1);
    }
}

#[test]
fn both_computers_see_the_sum_and_each_one_separately() {
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "實驗室 Windows");
    let mut b = Computer::new(ID_B, "MacBook");
    // 同一天、同一個工具、同一個模型：必須相加，不可只留較大的一台。
    a.add_session("a1", "2026-12-26", 3, 100);
    b.add_session("b1", "2026-12-26", 2, 40);
    a.publish(&folder);
    b.publish(&folder);

    assert_eq!(
        a.pull(&folder),
        [PullStatus::Updated(vec!["2026-12".into()])]
    );
    assert_eq!(
        b.pull(&folder),
        [PullStatus::Updated(vec!["2026-12".into()])]
    );
    for computer in [&a, &b] {
        assert_eq!(computer.total(&DeviceScope::All), 380);
    }
    assert_eq!(a.total(&DeviceScope::Local), 300);
    assert_eq!(a.total(&remote(ID_B)), 80);
    assert_eq!(b.total(&remote(ID_A)), 300);

    // 重複讀入不會重複計算，沒有變化的月份也不會重寫。
    assert_eq!(a.pull(&folder), [PullStatus::Unchanged]);
    assert_eq!(a.total(&DeviceScope::All), 380);
    assert!(b.publish(&folder).written_months.is_empty());

    let rows = a.day("2026-12-26", &remote(ID_B));
    let row = &rows[0].record.entry;
    assert_eq!(row.session_name.as_deref(), Some("標題 b1"));
    assert_eq!(row.cwd.as_deref(), Some("[MacBook]"));
    assert_eq!(row.transcript_path, None);
    let expected_key = format!("device:{ID_B}");
    assert_eq!(row.source_dir_key.as_deref(), Some(expected_key.as_str()));
}

#[test]
fn reparsed_moved_and_deleted_rows_follow_the_owner() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("s", "2026-11-30", 10, 10);
    a.add_session("other", "2026-11-30", 1, 5);
    a.publish(&folder);
    b.pull(&folder);
    assert_eq!(b.total(&DeviceScope::All), 105);

    // 重新解析後 10 筆變 7 筆，數字也不同。
    a.clear_session("s");
    a.add_session("s", "2026-11-30", 7, 20);
    a.publish(&folder);
    b.pull(&folder);
    assert_eq!(b.total(&DeviceScope::All), 145);

    // INSERT OR REPLACE 把同一筆從 11 月搬到 12 月，兩個月份都要更新。
    a.add(Row {
        session: "s",
        turn: 1,
        date: "2026-12-01",
        total: 20,
    });
    let report = a.publish(&folder);
    assert_eq!(report.written_months, ["2026-11", "2026-12"]);
    b.pull(&folder);
    assert_eq!(b.total(&DeviceScope::All), 145);

    // 整個月都沒有資料之後，舊月份要一起消失，舊檔案也要清掉。
    a.clear_session("s");
    a.clear_session("other");
    a.add_session("new", "2026-12-02", 1, 1);
    a.publish(&folder);
    assert_eq!(folder.month_files(ID_A).len(), 1);
    b.pull(&folder);
    assert_eq!(b.total(&DeviceScope::All), 1);
}

#[test]
fn incomplete_downloads_keep_the_last_good_data() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("s", "2026-12-01", 2, 10);
    a.publish(&folder);
    b.pull(&folder);

    a.add_session("s", "2026-12-01", 5, 10);
    a.add_session("t", "2026-11-01", 5, 10);
    a.publish(&folder);
    let good: Vec<(PathBuf, Vec<u8>)> = folder
        .month_files(ID_A)
        .into_iter()
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
    let manifest_path = folder.device(ID_A).join("manifest.json");
    let manifest = fs::read(&manifest_path).unwrap();
    let still_waiting = |b: &mut Computer| {
        assert!(matches!(b.pull(&folder)[..], [PullStatus::Waiting(_)]));
        assert_eq!(b.total(&DeviceScope::All), 20);
    };

    // 只下載一半；就算另一個月份是好的，也不可以只套用一部分。
    fs::write(&good[1].0, &good[1].1[..good[1].1.len() / 2]).unwrap();
    still_waiting(&mut b);
    // 內容被換成別的檔案。
    fs::write(&good[1].0, &good[0].1).unwrap();
    still_waiting(&mut b);
    // 月份檔還沒到。
    fs::remove_file(&good[1].0).unwrap();
    still_waiting(&mut b);
    // 目錄只下載一半，或整個不見。
    fs::write(&manifest_path, &manifest[..manifest.len() / 2]).unwrap();
    still_waiting(&mut b);
    fs::remove_file(&manifest_path).unwrap();
    still_waiting(&mut b);

    // 全部到齊後自動恢復；衝突副本不影響結果。
    fs::write(&manifest_path, &manifest).unwrap();
    fs::write(&good[1].0, &good[1].1).unwrap();
    fs::write(
        folder.device(ID_A).join("manifest (conflicted copy).json"),
        "{}",
    )
    .unwrap();
    fs::create_dir_all(folder.device(&format!("{ID_A} (1)"))).unwrap();
    assert!(matches!(b.pull(&folder)[..], [PullStatus::Updated(_)]));
    assert_eq!(b.total(&DeviceScope::All), 100);
}

/// 用 `content` 取代唯一的月份檔，並讓目錄與它完全相符。
fn forge_month(folder: &Folder, id: &str, content: &[u8], rows: usize) {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(content).unwrap();
    let compressed = encoder.finish().unwrap();
    let sha256 = hex::encode(Sha256::digest(content));
    let path = folder.device(id).join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["months"] = serde_json::json!({
        "2026-12": {"sha256": sha256, "rows": rows, "bytes": compressed.len()}
    });
    fs::write(&path, manifest.to_string()).unwrap();
    let file = format!("2026-12.{}.jsonl.gz", &sha256[..16]);
    fs::write(folder.device(id).join(file), compressed).unwrap();
}

#[test]
fn hostile_files_are_refused_even_when_the_manifest_matches() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("s", "2026-12-01", 2, 10);
    a.publish(&folder);
    b.pull(&folder);
    let row = r#"{"assistant_type":"claude","timestamp":"2026-12-01T00:00:00Z","date":"2026-12-01","session_id":"x","turn_no":1,"source_kind":"legacy","delta_total":7}"#;

    // 開頭是正常的列，後面才出問題；不可以留下前面那一筆。
    let bomb = [row.as_bytes(), b"\n", &vec![b' '; 64 << 20]].concat();
    forge_month(&folder, ID_A, &bomb, 2);
    let [PullStatus::Waiting(reason)] = &b.pull(&folder)[..] else {
        panic!("壓縮炸彈必須被拒絕");
    };
    assert_eq!(reason, "2026-12：第 2 行太長");
    let huge = row.replace(":7}", ":9223372036854775807}");
    for (content, rows) in [
        (format!("{row}\n{huge}\n"), 2),
        (format!("{row}\n{row}\n"), 1),
    ] {
        forge_month(&folder, ID_A, content.as_bytes(), rows);
        assert!(matches!(b.pull(&folder)[..], [PullStatus::Waiting(_)]));
    }
    assert_eq!(b.total(&DeviceScope::All), 20);

    // 確認上面被拒絕的是內容，不是偽造方式本身。
    forge_month(&folder, ID_A, format!("{row}\n").as_bytes(), 1);
    assert!(matches!(b.pull(&folder)[..], [PullStatus::Updated(_)]));
}

#[test]
fn only_rows_collected_here_are_published() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("from-a", "2026-12-01", 2, 10);
    a.publish(&folder);
    b.pull(&folder);
    b.add_session("from-b", "2026-12-01", 1, 10);
    b.add_session("imported", "2026-12-01", 1, 10);
    b.conn
        .execute(
            "UPDATE usage_entries SET import_batch_id = 'batch' WHERE session_id = 'imported'",
            [],
        )
        .unwrap();
    assert_eq!(b.publish(&folder).rows, 1);

    let text = folder.published_text(ID_B);
    assert!(text.contains("from-b"));
    assert!(!text.contains("from-a"));
    assert!(!text.contains("imported"));
}

#[test]
fn paths_never_reach_the_shared_folder() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    let secret = "/Users/SECRET-MARKER/.copilot";
    let key = hex::encode(secret);
    a.add_session("s", "2026-12-01", 1, 10);
    a.conn
        .execute(
            "UPDATE usage_entries SET cwd = ?1, transcript_path = ?1, source_dir_key = ?2,
                usage_identity = 'source=' || ?2 || ';call=abc',
                import_source_id = 'copilot-app:' || ?2 || ':s:call:abc'",
            params![secret, key],
        )
        .unwrap();
    a.publish(&folder);

    let text = folder.published_text(ID_A);
    assert!(!text.contains("SECRET-MARKER"));
    assert!(!text.contains(&key));
    assert!(!text.contains(&hex::encode("SECRET-MARKER")));

    b.pull(&folder);
    let rows = b.day("2026-12-01", &DeviceScope::All);
    let source = rows[0].record.import_source_id.as_deref().unwrap();
    assert!(source.starts_with("copilot-app:") && source.ends_with(":s:call:abc"));
}

#[test]
fn a_session_copied_to_another_computer_counts_once() {
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("copied", "2026-12-01", 3, 10);
    b.add_session("copied", "2026-12-01", 3, 10);
    // B 在副本上繼續對話，這些是新的用量。
    b.add(Row {
        session: "copied",
        turn: 4,
        date: "2026-12-02",
        total: 7,
    });
    a.publish(&folder);
    b.publish(&folder);
    a.pull(&folder);
    b.pull(&folder);
    assert_eq!(a.total(&DeviceScope::All), 37);
    assert_eq!(b.total(&DeviceScope::All), 37);
    // 單獨看某一台時，顯示那台實際擁有的資料。
    assert_eq!(a.total(&remote(ID_B)), 37);

    // 這台有這段對話就算在這台，對話內容才打得開。
    assert_eq!(a.owners(), [None]);
    assert_eq!(b.owners(), [None]);
    // 每日報表也不可重複：第一天 3 筆，第二天只有 B 的 1 筆。
    for computer in [&a, &b] {
        assert_eq!(computer.day("2026-12-01", &DeviceScope::All).len(), 3);
        assert_eq!(computer.day("2026-12-02", &DeviceScope::All).len(), 1);
    }
    // 第三台都沒有，算在較早加入的 A，而且只算一次。
    let mut c = Computer::new(ID_C, "C");
    c.pull(&folder);
    assert_eq!(c.total(&DeviceScope::All), 37);
    assert_eq!(c.owners(), [Some(ID_A.to_string())]);
}

#[test]
fn leftovers_of_a_copied_session_do_not_bring_back_its_cumulative_total() {
    // B 的副本多一筆沒有新用量的紀錄；若單獨留在 B，會用累計值 1000 再算一次。
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    for computer in [&a, &b] {
        computer.add_session("s", "2026-12-01", 1, 1000);
    }
    b.add(Row {
        session: "s",
        turn: 2,
        date: "2026-12-01",
        total: 1000,
    });
    b.conn
        .execute(
            "UPDATE usage_entries SET delta_input = 0, delta_total = 0 WHERE turn_no = 2",
            [],
        )
        .unwrap();
    // 只有累計值的 Session：A 到 1000，B 接著用到 1200，實際是 1200。
    a.add_cumulative("hook", 1, 1000);
    b.add_cumulative("hook", 1, 1000);
    b.add_cumulative("hook", 2, 1200);

    a.publish(&folder);
    b.publish(&folder);
    a.pull(&folder);
    b.pull(&folder);
    let mut c = Computer::new(ID_C, "C");
    c.pull(&folder);
    for computer in [&a, &b, &c] {
        assert_eq!(computer.total(&DeviceScope::All), 2200);
    }
}

#[test]
fn synced_rows_replace_an_older_manual_import_of_the_same_session() {
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "A");
    let b = Computer::new(ID_B, "B");
    // A 之前手動匯入過 B 的舊快照，當時第 2 回合只用到 10。
    a.add_session("from-b", "2026-12-01", 2, 10);
    a.add_session("only-imported", "2026-12-01", 1, 5);
    a.conn
        .execute("UPDATE usage_entries SET import_batch_id = 'batch'", [])
        .unwrap();
    b.add_session("from-b", "2026-12-01", 2, 10);
    b.add(Row {
        session: "from-b",
        turn: 2,
        date: "2026-12-01",
        total: 90,
    });
    b.publish(&folder);
    a.pull(&folder);
    assert_eq!(a.total(&DeviceScope::All), 105);
    assert_eq!(a.owners(), [None, Some(ID_B.to_string())]);
    // 切到「這台電腦」時維持原本的行為，匯入的資料都還在。
    assert_eq!(a.total(&DeviceScope::Local), 25);
}

#[test]
fn identical_rows_on_one_computer_are_all_kept() {
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "A");
    let b = Computer::new(ID_B, "B");
    a.add_session("s", "2026-12-01", 1, 10);
    b.add_session("s", "2026-12-01", 1, 10);
    // 只有識別欄位不同的兩次呼叫，指紋相同但都是真實用量。
    b.conn
        .execute(
            "INSERT INTO usage_entries (assistant_type, source_kind, timestamp, date, session_id,
                session_name, turn_no, model, tokens_input, tokens_output, tokens_total,
                delta_input, delta_output, delta_total, usage_identity)
             SELECT assistant_type, source_kind, timestamp, date, session_id, session_name, turn_no,
                model, tokens_input, tokens_output, tokens_total,
                delta_input, delta_output, delta_total, 'call-2' FROM usage_entries",
            [],
        )
        .unwrap();
    b.publish(&folder);
    a.pull(&folder);
    assert_eq!(a.total(&DeviceScope::All), 20);
}

#[test]
fn a_newer_format_is_reported_without_losing_data() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("s", "2026-12-01", 1, 10);
    a.publish(&folder);
    b.pull(&folder);
    fs::write(
        folder.device(ID_A).join("manifest.json"),
        r#"{"format": 2, "something": "new"}"#,
    )
    .unwrap();
    assert_eq!(b.pull(&folder), [PullStatus::NeedsUpdate]);
    assert_eq!(b.total(&DeviceScope::All), 10);
}

#[test]
fn a_sudden_loss_of_history_is_not_published_without_force() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    a.add_session("s", "2026-12-01", 200, 1);
    a.publish(&folder);
    let before = folder.published_text(ID_A);
    a.clear_session("s");
    a.add_session("s", "2026-12-01", 20, 1);
    assert!(publish(&a.conn, &folder.0, &a.device, false).is_err());
    assert_eq!(folder.published_text(ID_A), before);
    assert_eq!(
        publish(&a.conn, &folder.0, &a.device, true).unwrap().rows,
        20
    );
}

#[test]
fn losing_a_whole_old_month_is_blocked_even_when_most_rows_remain() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    let mut b = Computer::new(ID_B, "B");
    a.add_session("old", "2026-11-01", 140, 1);
    a.add_session("new", "2026-12-01", 200, 1);
    a.publish(&folder);
    b.pull(&folder);
    a.clear_session("old");
    let error = publish(&a.conn, &folder.0, &a.device, false).unwrap_err();
    assert!(error.contains("2026-11"), "{error}");
    b.pull(&folder);
    assert_eq!(b.total(&DeviceScope::All), 340);

    let report = publish(&a.conn, &folder.0, &a.device, true).unwrap();
    assert_eq!(report.removed_months, ["2026-11"]);
    b.pull(&folder);
    assert_eq!(b.total(&DeviceScope::All), 200);
}

#[test]
fn an_unreadable_previous_manifest_is_not_treated_as_a_first_publish() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    a.add_session("s", "2026-12-01", 200, 1);
    a.publish(&folder);
    a.clear_session("s");
    let manifest = folder.device(ID_A).join("manifest.json");
    let content = fs::read(&manifest).unwrap();
    fs::write(&manifest, &content[..content.len() / 2]).unwrap();
    assert!(publish(&a.conn, &folder.0, &a.device, false).is_err());
    // 較新版本寫的內容，連 --force 也不可以覆蓋。
    fs::write(&manifest, r#"{"format": 2}"#).unwrap();
    assert!(publish(&a.conn, &folder.0, &a.device, true).is_err());
}

#[test]
fn a_missing_shared_folder_is_an_error_instead_of_a_new_directory() {
    let a = Computer::new(ID_A, "A");
    let missing = std::env::temp_dir().join(format!("tui-missing-{}", Uuid::now_v7()));
    assert!(publish(&a.conn, &missing, &a.device, false).is_err());
    assert!(!missing.exists());
}

#[test]
fn unrelated_files_in_the_shared_folder_are_never_removed() {
    let folder = Folder::new();
    let a = Computer::new(ID_A, "A");
    a.add_session("s", "2026-12-01", 1, 1);
    a.publish(&folder);
    let mine = folder.device(ID_A).join("notes.txt");
    let odd = folder.device(ID_A).join("2026-12.my-backup.jsonl.gz");
    fs::write(&mine, "x").unwrap();
    fs::write(&odd, "x").unwrap();
    a.add_session("s", "2026-12-01", 2, 1);
    a.publish(&folder);
    assert!(mine.exists() && odd.exists());
}

#[test]
fn every_row_lands_in_exactly_one_month_even_with_odd_dates() {
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "A");
    let b = Computer::new(ID_B, "B");
    for (index, date) in [
        "2026-11-30",
        "2026-12-01",
        "2026-12",
        "unknown",
        "",
        "2026/12/01",
        "20261201",
    ]
    .into_iter()
    .enumerate()
    {
        b.add_session(&format!("s{index}"), date, 1, 10);
    }
    let report = b.publish(&folder);
    assert_eq!(report.rows, 7);
    assert_eq!(report.written_months, ["2026-11", "2026-12", "other"]);
    assert_eq!(
        folder
            .published_text(ID_B)
            .matches("\"session_id\"")
            .count(),
        7
    );
    assert!(matches!(a.pull(&folder)[..], [PullStatus::Updated(_)]));
    let pulled: usize = a
        .conn
        .query_row("SELECT COUNT(*) FROM remote_usage_entries", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(pulled, 7);
}

#[test]
fn a_file_that_vanishes_while_writing_leaves_the_previous_data_untouched() {
    let folder = Folder::new();
    let mut a = Computer::new(ID_A, "A");
    let b = Computer::new(ID_B, "舊名稱");
    b.add_session("s1", "2026-11-01", 1, 10);
    b.add_session("s2", "2026-12-01", 1, 20);
    b.publish(&folder);
    a.pull(&folder);
    let before = store::applied_months(&a.conn, ID_B).unwrap();

    let device = RemoteDevice {
        name: "新名稱".to_string(),
        ..store::list_devices(&a.conn).unwrap().remove(0)
    };
    let changed = ["2026-11".to_string(), "2026-12".to_string()];
    let result =
        store::replace_months(
            &mut a.conn,
            &device,
            &before,
            &changed,
            |month, _| match month {
                "2026-11" => Ok(()),
                _ => Err(ReplaceError::Unreadable("檔案還沒到".to_string())),
            },
        );
    assert!(matches!(result, Err(ReplaceError::Unreadable(_))));
    assert_eq!(a.total(&remote(ID_B)), 30);
    assert_eq!(store::applied_months(&a.conn, ID_B).unwrap(), before);
    assert_eq!(store::list_devices(&a.conn).unwrap()[0].name, "舊名稱");
}
