//! 設定教學：每個 Agent 的資料放在哪裡、找不找得到，以及啟用的步驟。

use super::{
    Kind as Note, Panel,
    sheet::{Kind as Open, Sheet, TEXT, marked_up},
};
use crate::{
    agents,
    calc::sessions,
    i18n::{self, Key, k, m, t, t_agent},
    text::{
        flow::{self, Inline, Look, Style},
        markdown::visible,
    },
    theme::{color, mix, palette},
    ui::{self, Hot, framed_logo, icon, label, mono},
};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};
use std::time::Duration;
use token_usage_insights::handlers::{self, AssistantSetupStatus, SetupInfoResponse};

/// 教學比其他對話框寬，左右的留白也不同。
const WIDTH: f32 = 900.0;
const SIDE: f32 = 24.0;
/// 複製按鈕的位置。
const COPY: f32 = 140.0;

const CODE: Style = Style {
    size: 13.6,
    height: 21.76,
    keep: true,
    code: flow::CODE,
};

pub(super) struct Guide {
    /// 目前看的 Agent；`all` 是資料來源清單。
    agent: String,
    /// 從清單點進來的，可以返回。
    listed: bool,
    info: Option<Result<Box<SetupInfoResponse>, String>>,
    /// 剛複製的是第幾段。
    copied: Option<(usize, Task<()>)>,
    _reading: Option<Task<()>>,
}

const MONO: Look = Look {
    bold: false,
    italic: false,
    strike: false,
    code: false,
    mono: true,
    marked: false,
    found: false,
    script: 0,
    link: None,
};

/// 教學裡的一段。
enum Part {
    /// 編號與標題，標題前面的編號是原版就有的。
    Title(Option<usize>, String),
    Text(String),
    /// 縮排的小步驟：說明與指令。
    Try(String, String),
    /// 程式碼與複製按鈕上的文字；沒有按鈕的是範例輸出。
    Code(String, Option<Key>),
}

type Step = Vec<Part>;

/// Agent 的資料來源；Antigravity 與 Copilot 各有命令列與桌面兩個。
fn sources<'a>(info: &'a SetupInfoResponse, agent: &str) -> Vec<&'a AssistantSetupStatus> {
    match agent {
        "antigravity" => vec![&info.antigravity, &info.antigravity_app],
        "copilot" => vec![&info.copilot, &info.copilot_app],
        "codex" => vec![&info.codex],
        "claude" => vec![&info.claude],
        "cursor" => vec![&info.cursor],
        "grok" => vec![&info.grok],
        "pi" => vec![&info.pi],
        "omp" => vec![&info.omp],
        "muse" => vec![&info.muse],
        "mcode" => vec![&info.mcode],
        _ => Vec::new(),
    }
}

/// 原版沒有 Muse 的教學，點開是空的；這裡不提供按鈕。
fn has_guide(agent: &str) -> bool {
    agent != "muse"
}

fn quote(text: &str, windows: bool) -> String {
    if windows {
        format!("'{}'", text.replace('\'', "''"))
    } else {
        format!("'{}'", text.replace('\'', r#"'"'"'"#))
    }
}

/// Copilot 的狀態列設定；`merged` 是已經有其他設定時的例子。
fn settings(command: &str, merged: bool) -> String {
    let command = serde_json::Value::from(command);
    let own = format!(
        "  \"statusLine\": {{\n    \"type\": \"command\",\n    \"command\": {command},\n    \"padding\": 1\n  }}"
    );
    let footer = "  \"footer\": {\n    \"showDirectory\": true,\n    \"showBranch\": true\n  },\n";
    format!("{{\n{}{own}\n}}", if merged { footer } else { "" })
}

/// Copilot CLI 要設定狀態列才會留下用量，步驟最多。
fn copilot(info: &SetupInfoResponse, cx: &App) -> Vec<Step> {
    let own = &info.copilot;
    let windows = info.platform == "windows";
    let q = |text: &str| quote(text, windows);
    let (script, source) = (q(&own.script_path), q(&own.source_script_path));
    let (folder, file) = (q(&own.dir_path), q(&own.settings_path));
    let command = if own.statusline_command.is_empty() {
        &own.script_path
    } else {
        &own.statusline_command
    };
    let install = if windows {
        format!(
            "New-Item -ItemType Directory -Force -Path {folder} | Out-Null; Copy-Item -LiteralPath {source} -Destination {script} -Force"
        )
    } else {
        format!("mkdir -p {folder} && cp {source} {script} && chmod +x {script}")
    };
    let edit = if windows { "notepad" } else { "vi" };
    let (try_script, check_file) = if windows {
        (
            format!(
                "Write-Output '{{}}' | powershell.exe -NoProfile -ExecutionPolicy Bypass -File {script} -Assistant copilot"
            ),
            format!("Get-Content -Raw -LiteralPath {file} | ConvertFrom-Json | Out-Null"),
        )
    } else {
        (format!("echo '{{}}' | {script}"), format!("jq . {file}"))
    };
    let title = |ix, key| Part::Title(Some(ix), t(key, cx).into());
    let text = |key| Part::Text(t(key, cx).into());
    let copy = |code: String| Part::Code(code, Some(k::BTN_COPY_CMD));
    let clone =
        "git clone https://github.com/doggy8088/TokenUsageInsights.git\ncd TokenUsageInsights";
    let sample = "Auto > GPT-5.3-Codex | #1 | in 22.8k | cache 22.0k/0 | out 61 | reasoning 29 | total 22.9k | ctx 9%";
    vec![
        vec![
            title(1, k::COPILOT_SETUP_STEP_CLONE),
            text(k::COPILOT_SETUP_STEP_CLONE_DESC),
            copy(clone.into()),
        ],
        vec![
            title(2, k::COPILOT_SETUP_STEP_1),
            text(k::COPILOT_SETUP_STEP_1_DESC),
            copy(install),
        ],
        vec![
            title(3, k::COPILOT_SETUP_STEP_2),
            text(k::COPILOT_SETUP_STEP_2_DESC),
            copy(format!("{edit} {file}")),
            text(k::SETUP_STEP_2_DESC2),
            Part::Code(settings(command, false), Some(k::BTN_COPY_CONFIG)),
        ],
        vec![
            title(4, k::COPILOT_SETUP_STEP_3),
            text(k::SETUP_STEP_3_DESC),
            Part::Code(settings(command, true), Some(k::BTN_COPY_MERGE_EXAMPLE)),
        ],
        vec![
            title(5, k::COPILOT_SETUP_STEP_4),
            text(k::COPILOT_SETUP_STEP_4_DESC),
        ],
        vec![
            title(6, k::COPILOT_SETUP_STEP_5),
            text(k::COPILOT_SETUP_STEP_5_DESC),
            Part::Code(sample.into(), None),
            Part::Text(format!("**{}**", t(k::SETUP_TROUBLESHOOTING, cx))),
            Part::Try(t(k::SETUP_TROUBLESHOOT_A, cx).into(), try_script),
            Part::Try(t(k::SETUP_TROUBLESHOOT_B, cx).into(), check_file),
        ],
    ]
}

fn antigravity(paths: &[String], cx: &App) -> Vec<Step> {
    let place = |ix: usize| paths.get(ix).map_or("", String::as_str);
    let path = |key, ix| Part::Text(format!("{} `{}`", t(key, cx), place(ix)));
    let files = "brain/<session-id>/.system_generated/logs/transcript_full.jsonl\nconversations/<session-id>.db";
    vec![
        vec![
            Part::Title(None, t(k::ANTIGRAVITY_SOURCE_TITLE, cx).into()),
            path(k::ANTIGRAVITY_SOURCE_PATH, 0),
            path(k::ANTIGRAVITY_APP_SOURCE_PATH, 1),
            Part::Code(files.into(), None),
        ],
        vec![
            Part::Title(None, t(k::ANTIGRAVITY_COST_TITLE, cx).into()),
            Part::Text(t(k::ANTIGRAVITY_COST_DESC, cx).into()),
        ],
    ]
}

/// 其他 Agent 都是同樣的三段：確認在使用、偵測到的路徑、費用怎麼算。
fn ordinary(agent: &str, path: &str, cx: &App) -> Vec<Step> {
    let language = i18n::lang(cx);
    let own = |key| t_agent(key, agent, cx).to_string();
    let found = match agent {
        "codex" => m::codex_setup_step_2_desc(language, path),
        "claude" => m::claude_setup_step_2_desc(language, path),
        "cursor" => m::cursor_setup_step_2_desc(language, path),
        "grok" => m::grok_setup_step_2_desc(language, path),
        "pi" => m::pi_setup_step_2_desc(language, path),
        "omp" => m::omp_setup_step_2_desc(language, path),
        "mcode" => m::mcode_setup_step_2_desc(language, path),
        _ => return Vec::new(),
    };
    [
        (k::SETUP_STEP_1, own(k::SETUP_STEP_1_DESC)),
        (k::SETUP_STEP_2, found),
        (k::SETUP_STEP_3, own(k::SETUP_STEP_3_DESC)),
    ]
    .into_iter()
    .enumerate()
    .map(|(ix, (title, text))| vec![Part::Title(Some(ix + 1), own(title)), Part::Text(text)])
    .collect()
}

impl Panel {
    /// 開啟目前 Agent 的教學；看全部時是資料來源清單。
    pub(super) fn open_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.wanted.agent.clone();
        let agent = if has_guide(&agent) {
            agent
        } else {
            agents::ALL.into()
        };
        let guide = Guide {
            agent,
            listed: false,
            info: None,
            copied: None,
            _reading: None,
        };
        self.open_sheet(Open::Guide(guide), window, cx);
        let pending = cx
            .background_executor()
            .spawn(async { handlers::setup_info() });
        let task = cx.spawn(async move |this, cx| {
            let info = pending.await;
            this.update(cx, |this, cx| {
                if let Some(guide) = this.guide() {
                    guide.info = Some(info.map(Box::new));
                }
                if let Some(sheet) = &this.sheet {
                    sheet.relabel();
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(guide) = self.guide() {
            guide._reading = Some(task);
        }
    }

    fn guide(&mut self) -> Option<&mut Guide> {
        match &mut self.sheet.as_mut()?.kind {
            Open::Guide(guide) => Some(guide),
            _ => None,
        }
    }

    /// 在清單與某個 Agent 的教學之間切換。
    fn turn_guide(&mut self, agent: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(guide) = self.guide() {
            guide.listed = agent != agents::ALL;
            guide.agent = agent.into();
            guide.copied = None;
        }
        if let Some(sheet) = &self.sheet {
            sheet.restart(window, cx);
        }
        cx.notify();
    }

    fn copy_code(&mut self, ix: usize, code: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                if let Some(guide) = this.guide() {
                    guide.copied = None;
                    cx.notify();
                }
            })
            .ok();
        });
        if let Some(guide) = self.guide() {
            guide.copied = Some((ix, reset));
        } else {
            self.notify(Note::Done, t(k::COPY_SUCCESS, cx), cx);
        }
        cx.notify();
    }

    pub(super) fn guide_sheet(
        &self,
        sheet: &Sheet,
        guide: &Guide,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let width = (f32::from(window.viewport_size().width) * 0.9).min(WIDTH);
        let room = width - 2.0 - SIDE * 2.0;
        let all = guide.agent == agents::ALL;
        let intro = if all {
            t(k::ALL_AGENTS_SETUP_INTRO, cx)
        } else {
            t_agent(k::SETUP_MODAL_INTRO, &guide.agent, cx)
        };
        let intro = marked_up(intro);
        let intro = sheet.text(0, &intro, TEXT, room, colors.secondary, window, cx);
        let body = ui::column()
            .p(px(SIDE))
            .gap(px(20.0))
            .child(div().mb(px(4.0)).child(intro));
        let home = self.home_dir();
        let body = match &guide.info {
            None => body.child(label(
                t(k::LOADING_DATA, cx),
                14.8,
                ui::REGULAR,
                colors.muted,
            )),
            Some(Err(error)) => {
                let error = ui::one_line(super::reason(error, i18n::lang(cx)));
                body.child(label(error, 14.8, ui::REGULAR, colors.red).cut())
            }
            Some(Ok(info)) if all => {
                let rows = agents::ids().enumerate();
                let rows =
                    rows.map(|(ix, id)| self.source_row(ix, id, info, &home, room, window, cx));
                let rows: Vec<_> = rows.collect();
                body.child(ui::column().mt(px(20.0)).gap(px(8.0)).children(rows))
            }
            Some(Ok(info)) => {
                let paths: Vec<_> = sources(info, &guide.agent)
                    .iter()
                    .map(|source| sessions::short(&source.data_path, &home))
                    .collect();
                let steps = match guide.agent.as_str() {
                    "copilot" => copilot(info, cx),
                    "antigravity" => antigravity(&paths, cx),
                    agent => {
                        let path = paths.first().map_or("", String::as_str);
                        ordinary(agent, path, cx)
                    }
                };
                let mut next = 1;
                let steps: Vec<_> = steps
                    .iter()
                    .map(|step| self.guide_step(sheet, guide, step, &mut next, room, window, cx))
                    .collect();
                let last = steps.len().saturating_sub(1);
                let steps = steps.into_iter().enumerate();
                body.children(
                    steps.map(|(ix, step)| step.when(ix < last, |step| step.mb(px(16.0)))),
                )
            }
        };
        let back = guide.listed.then(|| {
            let hot = Hot::new("guide-back", 0, window, cx);
            let tint = mix(colors.secondary, colors.text, hot.t);
            let name = t(k::SETUP_BACK_TO_SOURCES, cx);
            let button = hot
                .bind(ui::row())
                .role(Role::Button)
                .aria_label(name)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.turn_guide(agents::ALL, window, cx);
                }))
                .relative()
                .mb(px(8.0))
                .h(px(27.6))
                .pl(px(4.0))
                .pr(px(8.0))
                .gap(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(mix(colors.border, colors.border_strong, hot.t))
                .bg(colors.surface_2)
                .child(icon("chevron-left", 16.0, tint))
                .child(label(name, 12.0, ui::SEMIBOLD, tint))
                .children(hot.outer_ring(6.0, cx));
            div().flex().child(button).into_any_element()
        });
        let title = if all {
            t(k::ALL_AGENTS_SETUP_TITLE, cx)
        } else {
            t_agent(k::SETUP_MODAL_TITLE, &guide.agent, cx)
        };
        self.sheet_frame(sheet, title.into(), (width, None), back, body, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn source_row(
        &self,
        ix: usize,
        agent: &'static str,
        info: &SetupInfoResponse,
        home: &str,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let sources = sources(info, agent);
        let found = sources.iter().any(|source| source.exists);
        let paths = sources.iter().enumerate().map(|(part, source)| {
            let path = SharedString::from(ui::one_line(&sessions::short(&source.data_path, home)));
            div()
                .id(("source-path", ix * 10 + part))
                .tooltip(ui::hint(path.clone()))
                .flex()
                .child(
                    mono(path, 12.0, ui::REGULAR, colors.secondary)
                        .natural()
                        .cut(),
                )
        });
        let (state, tint) = if found {
            (k::AGENT_SOURCE_DETECTED, colors.green)
        } else {
            (k::AGENT_SOURCE_MISSING, colors.muted)
        };
        let state = t(state, cx);
        let guide = has_guide(agent).then(|| {
            let hot = Hot::new(("source-guide", ix), 0, window, cx);
            let name = t(k::AGENT_SOURCE_GUIDE, cx);
            let tint = mix(colors.secondary, colors.accent, hot.t);
            hot.bind(ui::row())
                .role(Role::Button)
                .aria_label(format!("{}: {name}", agents::name(agent)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.turn_guide(agent, window, cx);
                }))
                .relative()
                .h(px(29.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(mix(colors.border, colors.accent.alpha(0.42), hot.t))
                .bg(colors.surface_2)
                .child(label(name, 12.0, ui::SEMIBOLD, tint))
                .children(hot.outer_ring(6.0, cx))
        });
        // 名稱 1 份（至少 150）、路徑 2 份，狀態 112、按鈕 96，間隔 12。
        let left = room - 26.0 - 112.0 - 96.0 - 36.0;
        let name = (left / 3.0).max(150.0);
        let place = left - name;
        let line = colors.is(color(0xdbe4ee, 0.1), color(0x0f172a, 0.1));
        ui::row()
            .id(("source", ix))
            .test_support()
            .role(Role::ListItem)
            .aria_label(format!("{} · {state}", agents::name(agent)))
            .w(px(room))
            .px(px(12.0))
            .py(px(10.0))
            .min_h(px(if has_guide(agent) { 51.0 } else { 42.0 }))
            .gap(px(12.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(line)
            .bg(colors.is(color(0x101721, 1.0), color(0xffffff, 1.0)))
            .child(
                ui::row()
                    .flex_none()
                    .w(px(name))
                    .gap(px(14.0))
                    .child(framed_logo(agent, 18, cx))
                    .child(
                        label(agents::name(agent), 16.0, ui::SEMIBOLD, colors.text)
                            .natural()
                            .cut(),
                    ),
            )
            .child(
                ui::column()
                    .flex_none()
                    .w(px(place))
                    .gap(px(2.0))
                    .children(paths),
            )
            .child(
                ui::row()
                    .flex_none()
                    .w(px(112.0))
                    .gap(px(6.0))
                    .child(
                        div()
                            .size(px(8.0))
                            .flex_none()
                            .rounded_full()
                            .border_1()
                            .border_color(tint)
                            .when(found, |dot| dot.bg(tint)),
                    )
                    .child(label(state, 12.0, ui::BOLD, tint)),
            )
            .child(
                ui::row()
                    .flex_none()
                    .w(px(96.0))
                    .justify_end()
                    .children(guide),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn guide_step(
        &self,
        sheet: &Sheet,
        guide: &Guide,
        step: &Step,
        next: &mut usize,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let inner = room - 42.0;
        let parts = step.iter().map(|part| {
            let ix = *next;
            *next += 1;
            match part {
                Part::Title(number, name) => {
                    let name = SharedString::from(name.clone());
                    let number = number.map(|number| {
                        ui::row()
                            .flex_none()
                            .size(px(26.0))
                            .justify_center()
                            .rounded_full()
                            .bg(colors.surface_selected)
                            .child(
                                mono(format!("{number:02}"), 12.0, ui::BOLD, colors.accent)
                                    .spacing(0.48),
                            )
                    });
                    ui::row()
                        .id(("guide-title", ix))
                        .role(Role::Heading)
                        .aria_label(name.clone())
                        .mb(px(4.0))
                        .min_h(px(26.0))
                        .gap(px(12.0))
                        .children(number)
                        .child(label(name, 16.8, ui::SEMIBOLD, colors.accent).cut())
                        .into_any_element()
                }
                Part::Text(text) => {
                    let line = marked_up(text);
                    let text = sheet.text(ix, &line, TEXT, inner, colors.secondary, window, cx);
                    div().mb(px(4.0)).child(text).into_any_element()
                }
                Part::Code(code, copy) => {
                    self.guide_code(sheet, guide, ix, code, *copy, inner, window, cx)
                }
                Part::Try(text, code) => {
                    *next += 1;
                    let line = marked_up(text);
                    let room = inner - 12.0;
                    let text = sheet.text(ix, &line, TEXT, room, colors.secondary, window, cx);
                    let copy = Some(k::BTN_COPY_CMD);
                    let code = self.guide_code(sheet, guide, ix + 1, code, copy, room, window, cx);
                    // 上一段的下方已經有間距，兩個小步驟之間靠得比較近。
                    ui::column()
                        .mt(px(-8.0))
                        .pl(px(12.0))
                        .child(text)
                        .child(div().mt(px(-6.0)).child(code))
                        .into_any_element()
                }
            }
        });
        let parts: Vec<_> = parts.collect();
        ui::column()
            .p(px(20.0))
            .gap(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(colors.is(color(0xffffff, 0.04), colors.border))
            .bg(color(0xffffff, 0.016))
            .children(parts)
    }

    #[allow(clippy::too_many_arguments)]
    fn guide_code(
        &self,
        sheet: &Sheet,
        guide: &Guide,
        ix: usize,
        code: &str,
        copy: Option<Key>,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let space = room - 2.0 - 16.0 - if copy.is_some() { COPY } else { 16.0 };
        let tint = match copy {
            Some(_) => colors.text,
            // 狀態列範例是綠色的；檔案位置則是一般的程式碼。
            None if code.starts_with("Auto") => colors.green,
            None => colors.text,
        };
        let line = Inline::plain(visible(code), MONO);
        let view = sheet.wide(ix, &line, CODE, space, tint, window, cx);
        let done = guide.copied.as_ref().is_some_and(|copied| copied.0 == ix);
        let button = copy.map(|name| {
            let name = if done { k::COPY_SUCCESS } else { name };
            let name = t(name, cx);
            let hot = Hot::new(("guide-copy", ix), 180, window, cx);
            let code = code.to_string();
            let lit = if done { 0.0 } else { hot.t };
            let faint = colors.is(color(0xffffff, 1.0), color(0x0f172a, 1.0));
            let ground = if done {
                color(0x00ff87, 0.15)
            } else {
                faint.alpha(0.05 + 0.07 * lit)
            };
            let edge = if done {
                color(0x00ff87, 0.3)
            } else {
                mix(colors.border, colors.accent, lit)
            };
            let tint = if done {
                colors.green
            } else {
                mix(colors.secondary, colors.text, lit)
            };
            hot.bind(ui::row())
                .role(Role::Button)
                .aria_label(name)
                .on_click(cx.listener(move |this, _, _, cx| this.copy_code(ix, code.clone(), cx)))
                .absolute()
                .top(px(12.0 - hot.lift()))
                .right(px(12.0))
                .h(px(40.0))
                .px(px(12.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(edge)
                .bg(ground)
                .child(label(name, 12.0, ui::REGULAR, tint))
                .children(hot.outer_ring(6.0, cx))
        });
        div()
            .relative()
            .mt(px(12.0))
            .p(px(16.0))
            .min_h(px(if button.is_some() { 64.0 } else { 0.0 }))
            .rounded(px(8.0))
            .border_1()
            .border_color(colors.border)
            .bg(colors.is(color(0x080b11, 1.0), color(0xeef3f7, 1.0)))
            .child(view)
            .children(button)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_survive_awkward_folder_names() {
        assert_eq!(quote("/it's here", false), r#"'/it'"'"'s here'"#);
        assert_eq!(quote(r"C:\it's here", true), r"'C:\it''s here'");
    }

    #[test]
    fn the_settings_are_valid_json() {
        for merged in [false, true] {
            let text = settings(r#"/a "b"/statusline.sh"#, merged);
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["statusLine"]["command"], r#"/a "b"/statusline.sh"#);
            assert_eq!(value["footer"].is_object(), merged);
        }
    }
}
