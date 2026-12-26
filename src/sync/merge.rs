//! 合併本機與其他電腦的列，處理同一段對話出現在多台電腦的情況。

use crate::db::UsageDayRecordWithAssistant;
use std::collections::{HashMap, HashSet};

/// 同一段對話在不同電腦上的共同身分。刻意不含 `source_dir_key`，因為那是各台電腦
/// 自己的路徑。
type SessionKey = (String, Option<String>, String, Option<String>);

/// 合併規則：
///
/// - 一段對話只歸給一台電腦：正在看的這台有就歸這台（對話內容才打得開），否則歸給
///   ID 較小（較早加入）的電腦。
/// - 歸給同一台時，各台的列取聯集，完全相同的列只留一份。不可以只丟掉重複列、把剩下
///   的列留在另一台：沒有增量的 Session 是用最後一筆累計值計算，拆成兩段就會把前半段
///   重複算一次。
/// - 以前手動匯入的列，只要來源電腦已經同步同一段對話，就改用同步的版本。匯入的是
///   當時的舊快照，留著會和更新後的數字並存。
pub(crate) fn merge_devices(
    native: Vec<UsageDayRecordWithAssistant>,
    imported: Vec<UsageDayRecordWithAssistant>,
    remote: Vec<UsageDayRecordWithAssistant>,
) -> Vec<UsageDayRecordWithAssistant> {
    let remote_sessions: HashSet<SessionKey> = remote.iter().map(session_key).collect();
    let mut rows = native;
    rows.extend(
        imported
            .into_iter()
            .filter(|row| !remote_sessions.contains(&session_key(row))),
    );

    // 每段對話的歸屬，值是歸屬那一台的 `source_dir_key`。
    let mut owners: HashMap<SessionKey, Option<String>> = HashMap::new();
    let mut local_prints: HashMap<SessionKey, HashMap<String, usize>> = HashMap::new();
    for row in &rows {
        let key = session_key(row);
        if remote_sessions.contains(&key) {
            *local_prints
                .entry(key.clone())
                .or_default()
                .entry(fingerprint(row))
                .or_default() += 1;
            owners
                .entry(key)
                .or_insert_with(|| row.record.entry.source_dir_key.clone());
        }
    }
    let mut first_remote: HashMap<SessionKey, String> = HashMap::new();
    let mut shared: HashSet<SessionKey> = owners.keys().cloned().collect();
    for row in &remote {
        let key = session_key(row);
        let source = row.record.entry.source_dir_key.clone().unwrap_or_default();
        match first_remote.get_mut(&key) {
            Some(first) if *first != source => {
                if source < *first {
                    *first = source;
                }
                shared.insert(key);
            }
            Some(_) => {}
            None => {
                first_remote.insert(key, source);
            }
        }
    }

    // 已保留的份數。同一台電腦內指紋相同的多筆是各自獨立的用量，所以比對的是「第幾筆」。
    let mut kept = local_prints;
    let mut seen: HashMap<(String, SessionKey, String), usize> = HashMap::new();
    for mut row in remote {
        let key = session_key(&row);
        if !shared.contains(&key) {
            rows.push(row);
            continue;
        }
        let print = fingerprint(&row);
        let source = row.record.entry.source_dir_key.clone().unwrap_or_default();
        let nth = seen
            .entry((source, key.clone(), print.clone()))
            .and_modify(|count| *count += 1)
            .or_insert(1);
        let copies = kept
            .entry(key.clone())
            .or_default()
            .entry(print)
            .or_default();
        if *nth <= *copies {
            continue;
        }
        *copies += 1;
        row.record.entry.source_dir_key = owners
            .get(&key)
            .cloned()
            .unwrap_or_else(|| first_remote.get(&key).cloned());
        rows.push(row);
    }
    rows.sort_by(|a, b| a.record.entry.timestamp.cmp(&b.record.entry.timestamp));
    rows
}

fn session_key(row: &UsageDayRecordWithAssistant) -> SessionKey {
    let entry = &row.record.entry;
    (
        row.assistant_type.clone(),
        entry.source_kind.clone(),
        entry.session_id.clone(),
        crate::db::normalize_parent_session_id(entry.parent_session_id.clone()),
    )
}

fn fingerprint(row: &UsageDayRecordWithAssistant) -> String {
    let entry = &row.record.entry;
    format!(
        "{:?}",
        (
            entry.turn_no,
            &entry.timestamp,
            &entry.model,
            &entry.tokens,
            &entry.delta_tokens,
        )
    )
}
