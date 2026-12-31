//! 匯出、匯入與撤銷用量，以及立即同步。
//!
//! 這些是面板唯一會寫入資料庫的地方，都在自己的執行緒上做，做到一半不會被取消。

use super::{
    Kind as Note, Panel,
    notice::big_button,
    popup::Which,
    sheet::{Kind as Open, SIDE, Sheet, TEXT},
};
use crate::{
    agents,
    calc::time,
    i18n::{self, k, m, t},
    text::flow::{self, Inline, Style},
    text::markdown::visible,
    theme::{color, mix, palette},
    ui::{self, Hot, icon, label},
};
use futures::channel::oneshot;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};
use std::{
    io::Read as _,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use token_usage_insights::{
    collect, db,
    handlers::{self, UsageDayImportRequest},
    sync::DeviceScope,
};

/// 匯入檔案的大小上限，和網頁相同。
const LARGEST: u64 = 200_000_000;
/// 匯入確認與匯入紀錄的寬度。
const CONFIRM: f32 = 620.0;
const HISTORY: f32 = 720.0;

const NOTE: Style = Style {
    size: 12.0,
    height: 18.6,
    keep: false,
    code: flow::CODE,
};
const RESULT: Style = Style {
    size: 13.0,
    height: 18.85,
    keep: false,
    code: flow::CODE,
};

/// 讀好、還沒匯入的檔案。
pub(super) struct Import {
    file: Option<Arc<UsageDayImportRequest>>,
    name: String,
    /// 檔案標示的來源；舊檔案沒有。
    source: Option<String>,
    dates: String,
    count: usize,
    pub target: Option<String>,
    /// 正在寫入。
    working: bool,
    /// 第幾次開啟，寫入完成時才知道視窗是不是同一個。
    serial: usize,
}

/// 某個 Agent 最近的匯入。
pub(super) struct History {
    agent: String,
    batches: Option<Result<Vec<db::UsageImportBatch>, String>>,
    /// 按過一次「撤銷」，等待再次確認。
    asked: Option<String>,
    working: bool,
    _reading: Option<Task<()>>,
}

/// 檔案不能匯入的原因。
#[derive(Debug, PartialEq)]
enum Problem {
    NotJson,
    NoRecords,
    BadSource,
    UnknownSource(String),
    Other(String),
}

impl Problem {
    fn text(&self, cx: &App) -> String {
        let language = i18n::lang(cx);
        let reason = match self {
            Self::NotJson => return t(k::IMPORT_PARSE_FAILED, cx).into(),
            Self::NoRecords => t(k::IMPORT_EMPTY_RECORDS, cx).to_string(),
            Self::BadSource => t(k::IMPORT_INVALID_SOURCE, cx).to_string(),
            Self::UnknownSource(name) => m::import_unsupported_source(language, ui::one_line(name)),
            Self::Other(reason) => ui::one_line(super::reason(reason, language)),
        };
        m::import_failed(language, reason)
    }
}

/// 檢查檔案內容。規則和網頁相同，寫入前後端會再檢查一次。
fn read(content: &[u8], name: String) -> Result<Import, Problem> {
    // 有些編輯器存檔時會在最前面加上 BOM。
    let content = content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content);
    let mut whole: serde_json::Value =
        serde_json::from_slice(content).map_err(|_| Problem::NotJson)?;
    let count = whole["records"].as_array().map_or(0, Vec::len);
    if count == 0 {
        return Err(Problem::NoRecords);
    }
    let source = match &whole["assistant"] {
        serde_json::Value::Null => None,
        serde_json::Value::String(name) if !name.trim().is_empty() => {
            let agent = handlers::normalize_assistant_name(name);
            if !handlers::is_supported_assistant(&agent) {
                return Err(Problem::UnknownSource(name.clone()));
            }
            Some(agent)
        }
        _ => return Err(Problem::BadSource),
    };
    // 日期只用來說明內容；年份可能寫成數字。
    let dates = match &whole["date"] {
        serde_json::Value::String(date) => date.trim().to_string(),
        serde_json::Value::Number(date) => date.to_string(),
        _ => String::new(),
    };
    whole["date"] = dates.clone().into();
    let file = serde_json::from_value::<UsageDayImportRequest>(whole);
    let file = file.map_err(|error| Problem::Other(error.to_string()))?;
    Ok(Import {
        file: Some(Arc::new(file)),
        name,
        source,
        dates,
        count,
        target: None,
        working: false,
        serial: SERIAL.fetch_add(1, Ordering::Relaxed),
    })
}

static SERIAL: AtomicUsize = AtomicUsize::new(0);

fn read_file(path: &Path) -> Result<Import, Problem> {
    let describe = |error: std::io::Error| Problem::Other(error.to_string());
    let file = std::fs::File::open(path).map_err(describe)?;
    let mut content = Vec::new();
    // 檔案可能在選擇之後變大，所以讀取時才限制。
    file.take(LARGEST + 1)
        .read_to_end(&mut content)
        .map_err(describe)?;
    if content.len() as u64 > LARGEST {
        return Err(Problem::Other(format!("> {} MB", LARGEST / 1_000_000)));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    read(&content, name.into_owned())
}

/// 在自己的執行緒上做完，不佔用畫面。
pub(super) fn work<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> impl Future<Output = Result<T, String>> {
    let (done, result) = oneshot::channel();
    let started = std::thread::Builder::new()
        .name("writer".into())
        .spawn(move || {
            let _ = done.send(job());
        });
    async move {
        started.map_err(|error| error.to_string())?;
        // 執行緒出錯結束時收不到結果。
        result.await.unwrap_or_else(|_| Err("沒有完成".into()))
    }
}

impl Panel {
    /// 目前的報表能不能匯出：只有單一 Agent 的日報、月報與年報。
    pub(super) fn can_export(&self) -> bool {
        !self.wanted.period.is_range()
    }

    pub(super) fn is_collecting(&self) -> bool {
        self.collecting
    }

    /// 正在寫入資料庫。
    pub fn is_writing(&self) -> bool {
        self.writing
    }

    /// 一次只做一件會寫入或開啟檔案的事。
    pub(super) fn begin_writing(&mut self) -> bool {
        !std::mem::replace(&mut self.writing, true)
    }

    pub(super) fn end_writing(&mut self) {
        self.writing = false;
    }

    /// 立即同步：看板開著時請它做，否則由面板自己收集。
    pub(super) fn collect_now(&mut self, cx: &mut Context<Self>) {
        if !self.begin_writing() {
            return;
        }
        self.collecting = true;
        self.notify(Note::Info, t(k::SYNC_DB_LOADING, cx), cx);
        let database = self.lane.database().to_path_buf();
        let job = work(move || collect::collect_now(&database));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                (this.collecting, this.writing) = (false, false);
                match result {
                    Ok(()) => {
                        this.notify(Note::Done, t(k::SYNC_DB_SUCCESS, cx), cx);
                        this.fetch(cx);
                    }
                    Err(error) => {
                        let error = super::reason(&error, i18n::lang(cx));
                        let error = ui::one_line(error);
                        let text = format!("{}{error}", t(k::SYNC_DB_FAILED, cx));
                        this.notify(Note::Error, text, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.page.as_ref().map(|page| &page.devices);
        let elsewhere = match &self.wanted.device {
            DeviceScope::Remote(id) => own.is_some_and(|devices| {
                devices
                    .iter()
                    .any(|device| device.id == *id && !device.is_local)
            }),
            _ => false,
        };
        if elsewhere {
            self.notify(Note::Info, t(k::DEVICE_EXPORT_LOCAL_ONLY, cx), cx);
            return;
        }
        let Some(period) = self.wanted.period.text() else {
            self.notify(Note::Info, t(k::EXPORT_NO_DATA, cx), cx);
            return;
        };
        if !self.begin_writing() {
            return;
        }
        let agent = self.wanted.agent.clone();
        let scope = match period.len() {
            4 => "year",
            7 => "month",
            _ => "day",
        };
        let name = format!("token-usage-{agent}-{period}-{scope}-v1.json");
        let asked = period.clone();
        let pending = self.lane.read(move |conn| {
            let file = handlers::export_usage(conn, &agent, &asked)?;
            let content = file.map(|file| {
                let count = file.records.len();
                let text = serde_json::to_string_pretty(&file);
                text.map(|text| (count, text))
                    .map_err(|error| error.to_string())
            });
            content.transpose()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = pending.await;
            let (count, content) = match found {
                Ok(Some(found)) => found,
                other => {
                    this.update(cx, |this, cx| {
                        this.writing = false;
                        match other {
                            Err(error) => this.export_failed(&error, cx),
                            _ => this.notify(Note::Info, t(k::EXPORT_NO_DATA, cx), cx),
                        }
                    })
                    .ok();
                    return;
                }
            };
            // 有資料才問要存在哪裡。
            let folder = dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default();
            let asked = cx.update(|_, cx| cx.prompt_for_new_path(&folder, Some(&name)));
            let chosen = match asked {
                Ok(asked) => asked.await.ok().and_then(Result::ok).flatten(),
                Err(_) => None,
            };
            let saved = match chosen {
                Some(path) => Some(work(move || save(&path, &content)).await),
                None => None,
            };
            this.update(cx, |this, cx| {
                this.writing = false;
                match saved {
                    Some(Ok(())) => {
                        let language = i18n::lang(cx);
                        let text = m::usage_exported(language, count as u64, period);
                        this.notify(Note::Done, text, cx);
                    }
                    Some(Err(error)) => this.export_failed(&error, cx),
                    // 使用者按了取消。
                    None => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn export_failed(&mut self, error: &str, cx: &mut Context<Self>) {
        let language = i18n::lang(cx);
        let error = ui::one_line(super::reason(error, language));
        self.notify(Note::Error, m::export_failed(language, error), cx);
    }

    /// 開啟這個檔案的匯入確認，截圖與測試也用它。
    pub fn open_import(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.show_import(read_file(path), window, cx);
    }

    fn show_import(
        &mut self,
        file: Result<Import, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match file {
            Ok(file) => self.open_sheet(Open::Import(file), window, cx),
            Err(problem) => self.notify(Note::Error, problem.text(cx), cx),
        }
    }

    /// 選一個檔案，檢查過後開啟確認視窗。
    pub(super) fn choose_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.begin_writing() {
            return;
        }
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = asked.await.ok().and_then(Result::ok).flatten();
            let path = chosen.and_then(|paths| paths.into_iter().next());
            let read = match path {
                Some(path) => Some(work(move || Ok(read_file(&path))).await),
                None => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match read {
                    Some(Ok(file)) => this.show_import(file, window, cx),
                    Some(Err(error)) => {
                        this.show_import(Err(Problem::Other(error)), window, cx);
                    }
                    None => {}
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn import(&self) -> Option<&Import> {
        match &self.sheet.as_ref()?.kind {
            Open::Import(import) => Some(import),
            _ => None,
        }
    }

    fn import_mut(&mut self) -> Option<&mut Import> {
        match &mut self.sheet.as_mut()?.kind {
            Open::Import(import) => Some(import),
            _ => None,
        }
    }

    pub(super) fn set_import_target(&mut self, agent: Option<&str>, cx: &mut Context<Self>) {
        if let Some(import) = self.import_mut() {
            import.target = agent.map(str::to_string);
            if let Some(sheet) = &self.sheet {
                sheet.relabel();
            }
            cx.notify();
        }
    }

    fn run_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = self.lane.database().to_path_buf();
        if self.writing {
            return;
        }
        let Some(import) = self.import_mut().filter(|import| import.is_ready()) else {
            return;
        };
        let (Some(file), Some(target)) = (import.file.clone(), import.target.clone()) else {
            return;
        };
        import.working = true;
        let serial = import.serial;
        let (name, dates) = (import.name.clone(), import.dates.clone());
        let dates = if dates.is_empty() {
            t(k::IMPORT_ALL_DATES, cx).to_string()
        } else {
            dates
        };
        self.writing = true;
        cx.notify();
        let agent = target.clone();
        let job = work(move || {
            // 失敗時還要再試，所以檔案的內容留在視窗裡。
            let payload = UsageDayImportRequest {
                confirmed_assistant: Some(agent.clone()),
                source_file_name: Some(name),
                date: Some(dates),
                ..UsageDayImportRequest::clone(&file)
            };
            let mut conn = db::open_existing(&database)?;
            handlers::import_usage(&mut conn, &agent, "all", payload)
                .map_err(|error| error.message().to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, window, cx| {
                this.writing = false;
                // 寫入時可能已經關掉視窗，又開了另一個檔案。
                let mine = this.import().is_some_and(|import| import.serial == serial);
                if mine && result.is_ok() {
                    this.close_sheet(window, cx);
                } else if mine && let Some(import) = this.import_mut() {
                    import.working = false;
                }
                let language = i18n::lang(cx);
                match result {
                    Ok(summary) => {
                        let number = |count: usize| crate::calc::format::number(count as u64);
                        let (new, total) = (number(summary.imported), number(summary.total));
                        let mut text = m::usage_import_success(language, new, total);
                        if summary.skipped_duplicates > 0 {
                            let count = number(summary.skipped_duplicates);
                            text = format!("{text}; {}", m::usage_import_skipped(language, count));
                        }
                        if summary.skipped_conflicts > 0 {
                            let count = number(summary.skipped_conflicts);
                            text =
                                format!("{text}; {}", m::usage_import_conflicts(language, count));
                        }
                        this.notify(Note::Done, text, cx);
                        if this.wanted.agent == target {
                            this.fetch(cx);
                        } else {
                            this.show_agent(&target, cx);
                        }
                    }
                    Err(error) => this.notify(Note::Error, Problem::Other(error).text(cx), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let history = History {
            agent: self.wanted.agent.clone(),
            batches: None,
            asked: None,
            working: false,
            _reading: None,
        };
        self.open_sheet(Open::History(history), window, cx);
        self.read_history(cx);
    }

    fn history(&mut self) -> Option<&mut History> {
        match &mut self.sheet.as_mut()?.kind {
            Open::History(history) => Some(history),
            _ => None,
        }
    }

    fn read_history(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = self.history().map(|history| history.agent.clone()) else {
            return;
        };
        let pending = self
            .lane
            .read(move |conn| db::list_usage_import_batches(conn, &agent, 50));
        let task = cx.spawn(async move |this, cx| {
            let batches = pending.await;
            this.update(cx, |this, cx| {
                if let Some(history) = this.history() {
                    history.batches = Some(batches);
                    history.asked = None;
                }
                if let Some(sheet) = &this.sheet {
                    sheet.relabel();
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(history) = self.history() {
            history._reading = Some(task);
        }
    }

    /// 第一次按下只會要求確認，第二次才撤銷。
    fn undo_import(&mut self, batch: String, cx: &mut Context<Self>) {
        let database = self.lane.database().to_path_buf();
        let busy = self.writing;
        let Some(history) = self.history().filter(|history| !history.working) else {
            return;
        };
        cx.notify();
        if history.asked.as_ref() != Some(&batch) {
            history.asked = Some(batch);
            return;
        }
        if busy {
            return;
        }
        history.working = true;
        let agent = history.agent.clone();
        self.writing = true;
        let job = work(move || {
            let mut conn = db::open_existing(&database)?;
            db::rollback_usage_import_batch(&mut conn, &agent, &batch)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.writing = false;
                if let Some(history) = this.history() {
                    history.working = false;
                }
                let language = i18n::lang(cx);
                match result {
                    Ok(summary) => {
                        let count = summary.removed_records as u64;
                        let text = m::import_rollback_success(language, count);
                        this.notify(Note::Done, text, cx);
                        this.fetch(cx);
                    }
                    Err(error) => {
                        let error = ui::one_line(super::reason(&error, language));
                        let text = m::import_rollback_failed(language, error);
                        this.notify(Note::Error, text, cx);
                    }
                }
                this.read_history(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn import_sheet(
        &self,
        sheet: &Sheet,
        import: &Import,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let width = (f32::from(window.viewport_size().width) * 0.9).min(CONFIRM);
        let room = width - 2.0 - SIDE * 2.0;
        let intro = Inline::plain(t(k::IMPORT_CONFIRM_INTRO, cx), Default::default());
        let intro = sheet.text(0, &intro, TEXT, room, colors.secondary, window, cx);
        let source = import.source.as_deref().map(agents::name);
        let source = source.unwrap_or_else(|| t(k::IMPORT_UNKNOWN_SOURCE, cx).into());
        let dates = if import.dates.is_empty() {
            t(k::IMPORT_ALL_DATES, cx).into()
        } else {
            ui::one_line(&import.dates)
        };
        let facts = [
            (k::IMPORT_SOURCE_FILE, ui::one_line(&import.name)),
            (k::IMPORT_SOURCE_ASSISTANT, source),
            (k::IMPORT_DATE, dates),
            (
                k::IMPORT_RECORD_COUNT,
                crate::calc::format::number(import.count as u64),
            ),
        ];
        let half = (room - 12.0) / 2.0;
        let facts = facts.into_iter().enumerate().map(|(ix, (name, value))| {
            let value = SharedString::from(value);
            ui::column()
                .id(("import-fact", ix))
                .test_support()
                .aria_label(format!("{}: {value}", t(name, cx)))
                .tooltip(ui::hint(value.clone()))
                .w(px(half))
                .px(px(16.0))
                .py(px(14.0))
                .gap(px(6.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface_1)
                .child(label(t(name, cx), 12.0, ui::SEMIBOLD, colors.secondary).natural())
                .child(label(value, 14.0, ui::BOLD, colors.text).natural().cut())
        });
        let facts = ui::row().flex_wrap().gap(px(12.0)).children(facts);
        let (text, ground, edge, tint) = match import.check() {
            Check::Missing => (
                t(k::IMPORT_SELECT_TARGET_REQUIRED, cx).to_string(),
                colors.surface_1,
                colors.border,
                colors.secondary,
            ),
            Check::Mismatch(source, target) => {
                let (source, target) = (agents::name(source), agents::name(target));
                let red = color(0xff5c8a, 1.0);
                (
                    m::import_target_mismatch(language, source, target),
                    red.alpha(0.08),
                    red.alpha(0.45),
                    colors.red,
                )
            }
            Check::Ready(target) => {
                let target = agents::name(target);
                let green = color(0x31d0aa, 1.0);
                let text = if import.source.is_some() {
                    m::import_target_verified(language, target)
                } else {
                    m::import_legacy_target_verified(language, target)
                };
                (text, green.alpha(0.08), green.alpha(0.4), colors.green)
            }
        };
        let line = Inline::plain(text.clone(), Default::default());
        let result = sheet.text(1, &line, RESULT, room - 28.0, tint, window, cx);
        let result = div()
            .id("import-check")
            .test_support()
            .role(Role::Status)
            .aria_label(text)
            .px(px(13.0))
            .py(px(11.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(edge)
            .bg(ground)
            .child(result);
        let ready = import.is_ready();
        let cancel = big_button("import-cancel", t(k::CANCEL, cx), false, true, window, cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx)));
        let confirm = t(k::IMPORT_CONFIRM_BUTTON, cx);
        let confirm = big_button("import-confirm", confirm, true, ready, window, cx)
            .on_click(cx.listener(|this, _, window, cx| this.run_import(window, cx)));
        let body = ui::column()
            .p(px(SIDE))
            .gap(px(20.0))
            .child(div().mb(px(4.0)).child(intro))
            .child(facts)
            .child(
                ui::column()
                    .gap(px(6.0))
                    .child(label(
                        t(k::IMPORT_TARGET_ASSISTANT, cx),
                        12.0,
                        ui::SEMIBOLD,
                        colors.secondary,
                    ))
                    .child(self.import_target(import, window, cx)),
            )
            .child(result)
            .child(
                ui::row()
                    .justify_end()
                    .gap(px(10.0))
                    .child(cancel)
                    .child(confirm),
            );
        let title = t(k::IMPORT_CONFIRM_TITLE, cx).into();
        self.sheet_frame(sheet, title, (width, None), None, body, window, cx)
    }

    fn import_target(
        &self,
        import: &Import,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let hot = Hot::new("import-target", 180, window, cx);
        let shown: SharedString = match &import.target {
            Some(agent) => agents::name(agent).into(),
            None => t(k::IMPORT_TARGET_PLACEHOLDER, cx).into(),
        };
        let edge = if hot.focused {
            colors.accent
        } else {
            mix(colors.border, colors.border_strong, hot.t)
        };
        let name = t(k::IMPORT_TARGET_ASSISTANT, cx);
        hot.bind(ui::row())
            .role(Role::ComboBox)
            .aria_label(format!("{name}: {shown}"))
            .on_click(cx.listener(|this, _, window, cx| this.open(Which::Target, window, cx)))
            .relative()
            .w_full()
            .h(px(46.0))
            .px(px(16.0))
            .justify_between()
            .rounded(px(8.0))
            .border_1()
            .border_color(edge)
            .bg(mix(colors.select, colors.select_hover, hot.t))
            .child(label(shown, 16.0, ui::MEDIUM, colors.text))
            .child(icon("select-chevron", 16.0, colors.text))
            .child(ui::remember(self.boxes[Which::Target as usize].clone()))
            .children(hot.outer_ring(8.0, cx))
    }

    pub(super) fn history_sheet(
        &self,
        sheet: &Sheet,
        history: &History,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let width = (f32::from(window.viewport_size().width) * 0.9).min(HISTORY);
        let room = width - 2.0 - SIDE * 2.0;
        let intro = m::import_history_description(language, agents::name(&history.agent));
        let intro = Inline::plain(intro, Default::default());
        let intro = sheet.text(0, &intro, TEXT, room, colors.secondary, window, cx);
        let empty = |text: String| {
            div()
                .id("import-history-note")
                .test_support()
                .role(Role::Status)
                .aria_label(text.clone())
                .min_h(px(80.0))
                .px(px(18.0))
                .py(px(28.0))
                .flex()
                .justify_center()
                .rounded(px(12.0))
                .border_1()
                .border_dashed()
                .border_color(colors.border)
                .child(label(text, 16.0, ui::REGULAR, colors.secondary).cut())
                .into_any_element()
        };
        let list = match &history.batches {
            None => vec![empty(t(k::IMPORT_HISTORY_LOADING, cx).into())],
            Some(Err(error)) => {
                let error = ui::one_line(super::reason(error, language));
                vec![empty(m::import_history_failed(language, error))]
            }
            Some(Ok(batches)) if batches.is_empty() => {
                vec![empty(t(k::IMPORT_HISTORY_EMPTY, cx).into())]
            }
            Some(Ok(batches)) => (batches.iter().enumerate())
                .map(|(ix, batch)| self.import_batch(sheet, history, ix, batch, room, window, cx))
                .collect(),
        };
        let body = ui::column()
            .p(px(SIDE))
            .gap(px(20.0))
            .child(div().mb(px(4.0)).child(intro))
            .child(ui::column().gap(px(10.0)).children(list));
        let title = t(k::IMPORT_HISTORY_TITLE, cx).into();
        self.sheet_frame(sheet, title, (width, None), None, body, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn import_batch(
        &self,
        sheet: &Sheet,
        history: &History,
        ix: usize,
        batch: &db::UsageImportBatch,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let language = i18n::lang(cx);
        let undone = batch.rolled_back_at.is_some();
        let name = batch.source_file_name.as_deref().map(ui::one_line);
        let name = name.unwrap_or_else(|| t(k::IMPORT_UNKNOWN_FILE, cx).into());
        let name = SharedString::from(name);
        let undo = (!undone && batch.imported > 0).then(|| {
            let asked = history.asked.as_ref() == Some(&batch.id);
            let word = if asked {
                k::IMPORT_ROLLBACK_CONFIRM_BUTTON
            } else {
                k::IMPORT_ROLLBACK_BUTTON
            };
            (t(word, cx), asked)
        });
        let button = undo.map(|(word, asked)| {
            let hot = Hot::new(("import-undo", ix), 0, window, cx);
            let red = color(0xff5c8a, 1.0);
            let text = label(word, 16.0, ui::BOLD, colors.red);
            let width = (text.width(window, cx) + 26.0).max(92.0);
            let id = batch.id.clone();
            let button = hot
                .bind(ui::row())
                .role(Role::Button)
                .aria_label(format!("{word}: {name}"))
                .aria_toggled(asked.into())
                .on_click(cx.listener(move |this, _, _, cx| this.undo_import(id.clone(), cx)))
                .relative()
                .flex_none()
                .w(px(width))
                .h(px(42.0))
                .justify_center()
                .rounded(px(9.0))
                .border_1()
                .border_color(mix(red.alpha(0.35), colors.red, hot.t))
                .bg(red.alpha(0.08 + 0.06 * hot.t))
                .when(history.working, |button| button.opacity(0.5))
                .child(text)
                .children(hot.outer_ring(9.0, cx));
            (button, width)
        });
        let source = batch.source_assistant.as_deref().map(agents::name);
        let source = source.unwrap_or_else(|| t(k::IMPORT_UNKNOWN_SOURCE, cx).into());
        let number = |count: usize| crate::calc::format::number(count as u64);
        let counts = m::import_history_counts(
            language,
            number(batch.imported),
            batch.skipped_duplicates as u64,
            number(batch.total),
        );
        let mut first = format!("{source} · {} · {counts}", batch.date);
        if batch.skipped_conflicts > 0 {
            let conflicts = number(batch.skipped_conflicts);
            let conflicts = m::usage_import_conflicts(language, conflicts);
            first = format!("{first} · {conflicts}");
        }
        let when = chrono::DateTime::from_timestamp(batch.created_at, 0);
        let when = when.map(|when| time::moment(&when.to_rfc3339(), language));
        let mut second = when.flatten().unwrap_or("—".into());
        if undone {
            let removed = batch.removed_records as u64;
            second = format!(
                "{second} · {}",
                m::import_removed_records(language, removed)
            );
        }
        let wide = room - 34.0 - button.as_ref().map_or(0.0, |button| button.1 + 14.0);
        let note = Inline::plain(visible(&format!("{first}\n{second}")), Default::default());
        let note = sheet.text(ix + 1, &note, NOTE, wide, colors.secondary, window, cx);
        let (state, ground, tint) = if undone {
            let ground = color(0x94a3b8, 0.12);
            (k::IMPORT_STATUS_ROLLED_BACK, ground, colors.secondary)
        } else {
            (k::IMPORT_STATUS_ACTIVE, color(0x31d0aa, 0.1), colors.green)
        };
        let state = t(state, cx);
        ui::row()
            .id(("import-batch", ix))
            .test_support()
            .role(Role::Article)
            .aria_label(format!("{name} · {state} · {first} · {second}"))
            .px(px(16.0))
            .py(px(15.0))
            .gap(px(14.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_1)
            .child(
                ui::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.0))
                    .child(
                        ui::row()
                            .gap(px(8.0))
                            .h(px(22.0))
                            .child(
                                div()
                                    .id(("import-name", ix))
                                    .tooltip(ui::hint(name.clone()))
                                    .flex()
                                    .min_w_0()
                                    .child(label(name, 16.0, ui::BOLD, colors.text).cut()),
                            )
                            .child(
                                ui::row()
                                    .flex_none()
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .rounded_full()
                                    .bg(ground)
                                    .child(label(state, 11.0, ui::BOLD, tint)),
                            ),
                    )
                    .child(note),
            )
            .children(button.map(|button| button.0))
            .into_any_element()
    }
}

enum Check<'a> {
    Missing,
    Mismatch(&'a str, &'a str),
    Ready(&'a str),
}

impl Import {
    fn check(&self) -> Check<'_> {
        match (&self.source, &self.target) {
            (_, None) => Check::Missing,
            (Some(source), Some(target)) if source != target => Check::Mismatch(source, target),
            (_, Some(target)) => Check::Ready(target),
        }
    }

    fn is_ready(&self) -> bool {
        !self.working && matches!(self.check(), Check::Ready(_))
    }
}

/// 先寫到旁邊再改名，中途失敗不會留下一半的檔案，也不會弄壞原本的。
fn save(path: &Path, content: &str) -> Result<(), String> {
    let describe = |error: std::io::Error| error.to_string();
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.part", std::process::id()));
    let draft: PathBuf = path.with_file_name(name);
    std::fs::write(&draft, content).map_err(describe)?;
    std::fs::rename(&draft, path).map_err(|error| {
        let _ = std::fs::remove_file(&draft);
        describe(error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(content: &str) -> Problem {
        read(content.as_bytes(), "x.json".into()).err().unwrap()
    }

    #[test]
    fn broken_files_are_explained_before_anything_is_written() {
        assert_eq!(problem("{ not json"), Problem::NotJson);
        assert_eq!(problem("[]"), Problem::NoRecords);
        assert_eq!(problem(r#"{"records": []}"#), Problem::NoRecords);
        assert_eq!(
            problem(r#"{"assistant": 5, "records": [{}]}"#),
            Problem::BadSource
        );
        assert_eq!(
            problem(r#"{"assistant": "nobody", "records": [{}]}"#),
            Problem::UnknownSource("nobody".into())
        );
        assert!(matches!(
            problem(r#"{"assistant": "codex", "records": [{}]}"#),
            Problem::Other(_)
        ));
    }

    #[test]
    fn a_byte_order_mark_and_a_numeric_year_are_fine() {
        let record = r#"{"timestamp": "2026-12-05T00:00:00Z", "session_id": "s", "turn_no": 1}"#;
        let text = format!("\u{feff}{{\"date\": 2026, \"records\": [{record}]}}");
        let import = read(text.as_bytes(), "x.json".into()).ok().unwrap();
        assert_eq!((import.dates.as_str(), import.count), ("2026", 1));
    }

    #[test]
    fn the_target_must_match_the_file() {
        let record = r#"{"timestamp": "2026-12-05T00:00:00Z", "session_id": "s", "turn_no": 1}"#;
        let file = |source: &str| {
            let text = format!(r#"{{"date": " 2026-12 ", {source} "records": [{record}]}}"#);
            read(text.as_bytes(), "x.json".into()).ok().unwrap()
        };
        let mut import = file(r#""assistant": "claude-code","#);
        assert_eq!(import.source.as_deref(), Some("claude"));
        assert_eq!((import.dates.as_str(), import.count), ("2026-12", 1));
        assert!(!import.is_ready());
        import.target = Some("codex".into());
        assert!(!import.is_ready());
        import.target = Some("claude".into());
        assert!(import.is_ready());
        // 舊檔案沒有標示來源，由使用者決定。
        let mut old = file("");
        old.target = Some("codex".into());
        assert!(old.is_ready());
    }
}
