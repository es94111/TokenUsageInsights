//! 「測試連線」：用一個小檔案做一遍同步會用到的每個動作。

use super::seal::random_name;
use super::{Error, Got, Kind, Store, Tag, When};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    List,
    Write,
    Read,
    ReadUnchanged,
    ConditionalWrite,
    Delete,
    ConfirmDeleted,
}

#[derive(Debug, Default)]
pub struct Report {
    pub done: Vec<Step>,
    /// 不支援也能同步，只是兩台電腦用到同一個身分時，會晚一次才發現。
    pub conditional_writes: bool,
    /// 這個位置已經有資料的同步金鑰代號。
    pub key_ids: BTreeSet<String>,
    pub failed: Option<(Step, Error)>,
}

impl Report {
    pub(super) fn failed(error: Error) -> Self {
        Self {
            failed: Some((Step::List, error)),
            ..Self::default()
        }
    }
}

/// 失敗時也會刪掉測試用的檔案。
pub(super) fn check(store: &(impl Store + ?Sized), prefix: &str) -> Report {
    let key = format!("{prefix}v2/check/{}", random_name());
    let content = random_name().into_bytes();
    let mut report = Report::default();
    let mut written = false;
    let result = run(store, prefix, &key, &content, &mut report, &mut written);
    if result.is_err() && written && !report.done.contains(&Step::Delete) {
        let _ = store.delete(&key);
    }
    report.failed = result.err();
    report
}

fn run(
    store: &(impl Store + ?Sized),
    prefix: &str,
    key: &str,
    content: &[u8],
    report: &mut Report,
    written: &mut bool,
) -> Result<(), (Step, Error)> {
    let at = |step: Step| move |error: Error| (step, error);
    let wrong = |step: Step| Err((step, Error::new(Kind::Inconsistent)));

    let root = format!("{prefix}v2/");
    let found = store.list(&root).map_err(at(Step::List))?;
    report.key_ids = (found.iter())
        .filter_map(|meta| {
            Some(
                meta.key
                    .strip_prefix(&root)?
                    .split_once("/m/")?
                    .0
                    .to_string(),
            )
        })
        .collect();
    report.done.push(Step::List);

    // 沒收到回應的寫入也可能已經成功。
    *written = true;
    let tag = store
        .put(key, content, &When::Always)
        .map_err(at(Step::Write))?;
    report.done.push(Step::Write);

    match store.get(key, 1024, None).map_err(at(Step::Read))? {
        Got::Body(body, _) if body == content => report.done.push(Step::Read),
        _ => return wrong(Step::Read),
    }
    match store
        .get(key, 1024, Some(&tag))
        .map_err(at(Step::ReadUnchanged))?
    {
        Got::Unchanged => report.done.push(Step::ReadUnchanged),
        // 不支援時只是每次多下載一點，仍然可以同步。
        _ => report.done.push(Step::ReadUnchanged),
    }
    // 同步用到的兩種條件都要有效：該擋的會擋，符合的能寫。
    let mut works = true;
    for (when, expected) in [
        (When::Absent, false),
        (When::Matches(Tag("\"0\"".into())), false),
        (When::Matches(tag), true),
    ] {
        works &= match store.put(key, content, &when) {
            Ok(_) => expected,
            Err(error) if error.is_temporary() => return Err((Step::ConditionalWrite, error)),
            Err(error) => error.kind == Kind::Conflict && !expected,
        };
    }
    report.conditional_writes = works;
    report.done.push(Step::ConditionalWrite);
    store.delete(key).map_err(at(Step::Delete))?;
    report.done.push(Step::Delete);
    if !store
        .list(key)
        .map_err(at(Step::ConfirmDeleted))?
        .is_empty()
    {
        return wrong(Step::ConfirmDeleted);
    }
    report.done.push(Step::ConfirmDeleted);
    Ok(())
}
