//! 多台電腦同步的設定：S3 的位置與金鑰、測試連線、立即同步、暫停與中斷。
//!
//! 祕密只留在輸入框與鑰匙圈，不寫進設定檔、記錄或通知。

use super::{
    Kind as Note, Panel,
    import::work,
    notice::big_button,
    sheet::{Kind as Open, SIDE, Sheet, TEXT, marked_up},
};
use crate::{
    i18n::{self, Key, k, m, t},
    text::{
        flow::{self, Inline, Style},
        markdown::visible,
    },
    theme::{color, mix, palette},
    ui::{self, Hot, icon, label},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window,
    component::input::{Input, InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::PathBuf;
use token_usage_insights::sync::cloud::{
    self, KeyProblem, Report, Step, SyncKey,
    place::{Invalid, Place},
    secrets::{Problem, Secrets},
    session::{self, Current, Draft},
};

const WIDTH: f32 = 720.0;
const GAP: f32 = 16.0;
const FIELD: f32 = 42.0;

const NOTE: Style = Style {
    size: 12.0,
    height: 18.6,
    keep: false,
    code: flow::CODE,
};
const RESULT: Style = Style {
    size: 13.0,
    height: 19.5,
    keep: false,
    code: flow::CODE,
};

/// 每一個輸入框，依畫面上的順序。
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Name,
    Endpoint,
    Bucket,
    Region,
    Prefix,
    Access,
    Secret,
    SyncKey,
}

impl Field {
    const ALL: [Self; 8] = [
        Self::Name,
        Self::Endpoint,
        Self::Bucket,
        Self::Region,
        Self::Prefix,
        Self::Access,
        Self::Secret,
        Self::SyncKey,
    ];

    fn name(self) -> Key {
        match self {
            Self::Name => k::CLOUD_NAME,
            Self::Endpoint => k::CLOUD_ENDPOINT,
            Self::Bucket => k::CLOUD_BUCKET,
            Self::Region => k::CLOUD_REGION,
            Self::Prefix => k::CLOUD_PREFIX,
            Self::Access => k::CLOUD_ACCESS_KEY,
            Self::Secret => k::CLOUD_SECRET_KEY,
            Self::SyncKey => k::CLOUD_SYNC_KEY,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Name => "cloud-name",
            Self::Endpoint => "cloud-endpoint",
            Self::Bucket => "cloud-bucket",
            Self::Region => "cloud-region",
            Self::Prefix => "cloud-prefix",
            Self::Access => "cloud-access",
            Self::Secret => "cloud-secret",
            Self::SyncKey => "cloud-key",
        }
    }

    fn is_secret(self) -> bool {
        matches!(self, Self::Secret | Self::SyncKey)
    }

    /// 格式範例，每種語言都相同。
    fn example(self) -> &'static str {
        match self {
            Self::Endpoint => "https://s3.eu-amsterdam-1.megas4.com",
            Self::Bucket => "token-usage",
            Self::SyncKey => "TUI1-…",
            _ => "",
        }
    }
}

/// 正在做的事。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Doing {
    Testing,
    Saving,
    Syncing,
    Leaving,
}

/// 表單下方的說明。
enum Message {
    /// 還在做；結果出來前不要讓人以為沒有反應。
    Busy(Doing),
    /// 填寫的內容不正確，以及是哪一格。
    Wrong(Field, Key),
    Failed(Option<Step>, cloud::Error),
    /// 其他失敗，內容由後端說明。
    Broken(String),
    /// 測試通過；`bool` 是這個 bucket 已經有同一把金鑰的資料。
    Passed(bool),
    /// 這個 bucket 的資料用的是另一把同步金鑰。
    OtherKey,
    Saved,
}

pub(super) struct Cloud {
    fields: Vec<Entity<InputState>>,
    titles: bool,
    /// 已經儲存的設定；沒有設定過時是 `None`。
    saved: Option<cloud::config::Config>,
    /// 已經存在鑰匙圈的金鑰，輸入框留空代表沿用。
    kept: Option<Secrets>,
    keychain: Option<Problem>,
    shared_folder: Option<PathBuf>,
    doing: Option<Doing>,
    message: Option<Message>,
    /// 剛產生的同步金鑰，儲存前提醒先收好。
    fresh: bool,
    /// 顯示同步金鑰的內容。
    shown: bool,
    /// 按過一次「中斷連線」或「仍要送出」。
    asked: Option<Doing>,
    /// 送出被擋下，使用者可以選擇覆蓋。
    can_force: bool,
    loaded: bool,
    _reading: Option<Task<()>>,
    _typed: Vec<Subscription>,
}

impl Cloud {
    fn field(&self, field: Field) -> &Entity<InputState> {
        &self.fields[field as usize]
    }

    fn text(&self, field: Field, cx: &App) -> String {
        self.field(field).read(cx).value().trim().to_string()
    }

    /// 輸入框留空時沿用鑰匙圈裡的金鑰。
    fn secrets(&self, cx: &App) -> Result<Secrets, (Field, Key)> {
        let kept = self.kept.as_ref();
        let pick = |field: Field, kept: Option<&String>| {
            let typed = self.text(field, cx);
            match kept.filter(|_| typed.is_empty()) {
                Some(kept) => Ok(kept.clone()),
                None if typed.is_empty() => Err((field, k::CLOUD_MISSING)),
                None => Ok(typed),
            }
        };
        let access_key_id = pick(Field::Access, kept.map(|kept| &kept.access_key_id))?;
        let secret_access_key = pick(Field::Secret, kept.map(|kept| &kept.secret_access_key))?;
        let sync_key = pick(Field::SyncKey, kept.map(|kept| &kept.sync_key))?;
        let key = SyncKey::from_code(&sync_key).map_err(|problem| {
            let reason = match problem {
                KeyProblem::NotAKey => k::CLOUD_KEY_NOT_A_KEY,
                KeyProblem::Incomplete => k::CLOUD_KEY_INCOMPLETE,
                KeyProblem::Typo => k::CLOUD_KEY_TYPO,
            };
            (Field::SyncKey, reason)
        })?;
        Ok(Secrets {
            access_key_id,
            secret_access_key,
            sync_key: key.to_code().to_string(),
        })
    }

    fn draft(&self, cx: &App) -> Result<Draft, (Field, Key)> {
        let name = self.text(Field::Name, cx);
        if name.is_empty() {
            return Err((Field::Name, k::CLOUD_MISSING));
        }
        for field in [Field::Endpoint, Field::Bucket] {
            if self.text(field, cx).is_empty() {
                return Err((field, k::CLOUD_MISSING));
            }
        }
        let place = Place::parse(
            &self.text(Field::Endpoint, cx),
            &self.text(Field::Region, cx),
            &self.text(Field::Bucket, cx),
            &self.text(Field::Prefix, cx),
        );
        let place = place.map_err(|invalid| match invalid {
            Invalid::EndpointFormat => (Field::Endpoint, k::CLOUD_BAD_ENDPOINT),
            Invalid::NeedsHttps => (Field::Endpoint, k::CLOUD_NEEDS_HTTPS),
            Invalid::CredentialsInUrl => (Field::Endpoint, k::CLOUD_SECRET_IN_URL),
            Invalid::EndpointHasPath => (Field::Endpoint, k::CLOUD_ENDPOINT_PATH),
            Invalid::BucketInEndpoint => (Field::Endpoint, k::CLOUD_BUCKET_IN_ENDPOINT),
            Invalid::BucketName => (Field::Bucket, k::CLOUD_BAD_BUCKET),
            Invalid::Prefix => (Field::Prefix, k::CLOUD_BAD_PREFIX),
        })?;
        // 換了位置還沿用舊的秘密金鑰，等於把它送到另一個伺服器。
        let moved = self.saved.as_ref().is_some_and(|saved| {
            saved.endpoint.trim_end_matches('/') != place.endpoint.as_str().trim_end_matches('/')
        });
        if moved && self.text(Field::Secret, cx).is_empty() {
            return Err((Field::Secret, k::CLOUD_RETYPE_SECRET));
        }
        Ok(Draft {
            place,
            secrets: self.secrets(cx)?,
            titles: self.titles,
            name,
        })
    }

    fn is_busy(&self) -> bool {
        self.doing.is_some()
    }
}

impl Panel {
    pub(super) fn open_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut typed = Vec::new();
        let fields = Field::ALL.map(|field| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(field.is_secret())
                    .placeholder(field.example())
            });
            typed.push(cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(cloud) = this.cloud_mut()
                {
                    // 內容改變後，舊的結果就不算數了。
                    (cloud.asked, cloud.can_force) = (None, false);
                    if !cloud.is_busy() {
                        cloud.message = None;
                    }
                    this.relabel_sheet();
                    cx.notify();
                }
            }));
            input
        });
        let cloud = Cloud {
            fields: fields.into(),
            titles: true,
            saved: None,
            kept: None,
            keychain: None,
            shared_folder: None,
            doing: None,
            message: None,
            fresh: false,
            shown: false,
            asked: None,
            can_force: false,
            loaded: false,
            _reading: None,
            _typed: typed,
        };
        self.open_sheet(Open::Cloud(cloud), window, cx);
        self.read_cloud(window, cx);
    }

    fn cloud(&self) -> Option<&Cloud> {
        match &self.sheet.as_ref()?.kind {
            Open::Cloud(cloud) => Some(cloud),
            _ => None,
        }
    }

    fn cloud_mut(&mut self) -> Option<&mut Cloud> {
        match &mut self.sheet.as_mut()?.kind {
            Open::Cloud(cloud) => Some(cloud),
            _ => None,
        }
    }

    fn relabel_sheet(&self) {
        if let Some(sheet) = &self.sheet {
            sheet.relabel();
        }
    }

    fn sync_folder(&self) -> PathBuf {
        let database = self.lane.database();
        database.parent().map(Into::into).unwrap_or_default()
    }

    /// 讀取目前的設定。鑰匙圈可能要等使用者解鎖，所以不在畫面的執行緒上做。
    fn read_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.sync_folder();
        let job = work(move || session::current(&folder));
        let task = cx.spawn_in(window, async move |this, cx| {
            let current = job.await;
            this.update_in(cx, |this, window, cx| this.show_cloud(current, window, cx))
                .ok();
        });
        if let Some(cloud) = self.cloud_mut() {
            cloud._reading = Some(task);
        }
    }

    fn show_cloud(
        &mut self,
        current: Result<Current, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cloud) = self.cloud_mut() else {
            return;
        };
        cloud.loaded = true;
        match current {
            Ok(current) => {
                let mut texts = vec![(Field::Name, current.name)];
                if let Some(config) = &current.config {
                    texts.extend([
                        (Field::Endpoint, config.endpoint.clone()),
                        (Field::Bucket, config.bucket.clone()),
                        (Field::Region, config.region.clone()),
                        (Field::Prefix, config.prefix.clone()),
                    ]);
                    cloud.titles = config.titles;
                }
                (cloud.kept, cloud.keychain) = match current.secrets {
                    Ok(kept) => (kept, None),
                    Err(problem) => (None, Some(problem)),
                };
                if let Some(kept) = &cloud.kept {
                    // 存取金鑰代號不是祕密，顯示出來才知道用的是哪一把。
                    texts.push((Field::Access, kept.access_key_id.clone()));
                }
                cloud.saved = current.config;
                cloud.shared_folder = current.shared_folder;
                let inputs: Vec<_> = (texts.into_iter())
                    .map(|(field, text)| (cloud.field(field).clone(), text))
                    .collect();
                for (input, text) in inputs {
                    input.update(cx, |input, cx| input.set_value(text, window, cx));
                }
            }
            Err(error) => cloud.message = Some(Message::Broken(error)),
        }
        self.relabel_sheet();
        cx.notify();
    }

    /// 產生新的同步金鑰。只放進輸入框並顯示出來，由使用者自己收好。
    fn make_sync_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cloud) = self.cloud_mut().filter(|cloud| !cloud.is_busy()) else {
            return;
        };
        (cloud.fresh, cloud.shown) = (true, true);
        let input = cloud.field(Field::SyncKey).clone();
        let code = SyncKey::generate().to_code();
        input.update(cx, |input, cx| {
            input.set_masked(false, window, cx);
            input.set_value(code.to_string(), window, cx);
        });
        self.relabel_sheet();
        cx.notify();
    }

    /// 顯示或隱藏同步金鑰；沒有輸入過就從鑰匙圈的那一把帶入。
    fn toggle_sync_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cloud) = self.cloud_mut() else {
            return;
        };
        cloud.shown = !cloud.shown;
        let shown = cloud.shown;
        let input = cloud.field(Field::SyncKey).clone();
        let kept = cloud.kept.as_ref().map(|kept| kept.sync_key.clone());
        input.update(cx, |input, cx| {
            if let Some(kept) =
                kept.filter(|kept| input.value().is_empty() || input.value() == *kept)
            {
                let text = if shown { kept } else { String::new() };
                input.set_value(text, window, cx);
            }
            input.set_masked(!shown, window, cx);
        });
        cx.notify();
    }

    /// 開始做一件事；已經在做別的時回傳 `false`。
    fn begin_cloud(&mut self, doing: Doing, cx: &mut Context<Self>) -> bool {
        if self.is_writing() {
            return false;
        }
        let Some(cloud) = self.cloud_mut().filter(|cloud| cloud.loaded) else {
            return false;
        };
        cloud.doing = Some(doing);
        cloud.message = Some(Message::Busy(doing));
        cloud.asked = None;
        self.begin_writing();
        self.relabel_sheet();
        cx.notify();
        true
    }

    /// 做完了。視窗可能已經關掉，這時只結束工作。
    fn end_cloud(&mut self, message: Option<Message>, cx: &mut Context<Self>) {
        self.end_writing();
        if let Some(cloud) = self.cloud_mut() {
            cloud.doing = None;
            cloud.message = message;
        }
        self.relabel_sheet();
        cx.notify();
    }

    /// 測試連線；`save` 時通過後儲存並馬上同步一次。
    fn check_cloud(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cloud) = self.cloud().filter(|cloud| !cloud.is_busy()) else {
            return;
        };
        let draft = match cloud.draft(cx) {
            Ok(draft) => draft,
            Err((field, reason)) => {
                let input = cloud.field(field).clone();
                input.update(cx, |input, cx| input.focus(window, cx));
                if let Some(cloud) = self.cloud_mut() {
                    cloud.message = Some(Message::Wrong(field, reason));
                }
                self.relabel_sheet();
                cx.notify();
                return;
            }
        };
        let doing = if save { Doing::Saving } else { Doing::Testing };
        if !self.begin_cloud(doing, cx) {
            return;
        }
        let folder = self.sync_folder();
        let job = work(move || {
            let report = draft.test();
            let known = SyncKey::from_code(&draft.secrets.sync_key).map(|key| key.id());
            let known = known.unwrap_or_default();
            let same = report.key_ids.contains(&known);
            // 默默建立第二份會讓兩台電腦永遠看不到彼此。
            let other = !same && !report.key_ids.is_empty();
            let passed = report.failed.is_none() && !other;
            if save && passed {
                draft.save(&folder, &report)?;
            }
            Ok((report, same, other))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, window, cx| {
                let message = match result {
                    Err(error) => Message::Broken(error),
                    Ok((
                        Report {
                            failed: Some((step, error)),
                            ..
                        },
                        ..,
                    )) => Message::Failed(Some(step), error),
                    Ok((_, _, true)) => Message::OtherKey,
                    Ok((_, same, _)) if !save => Message::Passed(same),
                    Ok(_) => {
                        this.end_cloud(None, cx);
                        this.saved_cloud(window, cx);
                        return;
                    }
                };
                this.end_cloud(Some(message), cx);
            })
            .ok();
        })
        .detach();
    }

    /// 設定已經儲存：清掉輸入框裡的祕密，馬上同步一次。
    fn saved_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cloud) = self.cloud_mut() {
            (cloud.fresh, cloud.shown) = (false, false);
            let secrets = [Field::Secret, Field::SyncKey].map(|field| cloud.field(field).clone());
            for input in secrets {
                input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.set_masked(true, window, cx);
                });
            }
        }
        self.read_cloud(window, cx);
        self.sync_cloud(false, window, cx);
    }

    fn sync_cloud(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.begin_cloud(Doing::Syncing, cx) {
            return;
        }
        let database = self.lane.database().to_path_buf();
        let job = work(move || Ok(session::sync_now(&database, force)));
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, _, cx| {
                let result = match result {
                    Ok(result) => result,
                    Err(error) => Err(error.into()),
                };
                let done = result.is_ok();
                let (message, can_force) = match result {
                    Ok(()) => (Message::Saved, false),
                    Err(failure) => (Message::Broken(failure.reason), failure.can_force),
                };
                this.end_cloud(Some(message), cx);
                if let Some(cloud) = this.cloud_mut() {
                    cloud.can_force = can_force;
                } else if done {
                    this.notify(Note::Done, t(k::CLOUD_SYNCED, cx), cx);
                }
                // 失敗時也可能已經讀到一部分電腦。
                this.fetch(cx);
            })
            .ok();
        })
        .detach();
    }

    fn pause_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paused) = self
            .cloud()
            .filter(|cloud| !cloud.is_busy())
            .and_then(|cloud| Some(!cloud.saved.as_ref()?.paused))
        else {
            return;
        };
        if let Err(error) = session::set_paused(&self.sync_folder(), paused) {
            if let Some(cloud) = self.cloud_mut() {
                cloud.message = Some(Message::Broken(error));
            }
            self.relabel_sheet();
        }
        self.read_cloud(window, cx);
        self.fetch(cx);
    }

    /// 第一次按下只會要求確認。
    fn leave_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cloud) = self.cloud_mut().filter(|cloud| !cloud.is_busy()) else {
            return;
        };
        cx.notify();
        if cloud.asked != Some(Doing::Leaving) {
            cloud.asked = Some(Doing::Leaving);
            return;
        }
        if !self.begin_cloud(Doing::Leaving, cx) {
            return;
        }
        let folder = self.sync_folder();
        let job = work(move || session::disconnect(&folder));
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, window, cx| {
                this.end_cloud(result.as_ref().err().cloned().map(Message::Broken), cx);
                if result.is_ok() {
                    this.close_sheet(window, cx);
                    this.notify(Note::Done, t(k::CLOUD_LEFT, cx), cx);
                    this.fetch(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn cloud_sheet(
        &self,
        sheet: &Sheet,
        cloud: &Cloud,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let width = (f32::from(window.viewport_size().width) * 0.9).min(WIDTH);
        let room = width - 2.0 - SIDE * 2.0;
        let half = if room < 480.0 {
            room
        } else {
            (room - GAP) / 2.0
        };
        let text = |ix: usize, text: &str, style: Style, tint: Hsla, window: &Window, cx: &App| {
            sheet.text(ix, &marked_up(text), style, room, tint, window, cx)
        };
        let intro = text(0, t(k::CLOUD_INTRO, cx), TEXT, colors.secondary, window, cx);
        let private = text(1, t(k::CLOUD_PRIVACY, cx), NOTE, colors.muted, window, cx);
        let folder = cloud.shared_folder.as_ref().map(|folder| {
            let folder = visible(&folder.display().to_string());
            let folder = m::cloud_replaces_folder(i18n::lang(cx), folder);
            text(2, &folder, NOTE, colors.gold, window, cx)
        });
        let pair = |a: Div, b: Div| {
            ui::row()
                .items_start()
                .flex_wrap()
                .gap(px(GAP))
                .child(a)
                .child(b)
        };
        let place = ui::column()
            .gap(px(GAP))
            .child(self.cloud_field(cloud, Field::Endpoint, room, window, cx))
            .child(pair(
                self.cloud_field(cloud, Field::Bucket, half, window, cx),
                self.cloud_field(cloud, Field::Region, half, window, cx),
            ))
            .child(pair(
                self.cloud_field(cloud, Field::Access, half, window, cx),
                self.cloud_field(cloud, Field::Secret, half, window, cx),
            ))
            .child(pair(
                self.cloud_field(cloud, Field::Prefix, half, window, cx),
                self.cloud_field(cloud, Field::Name, half, window, cx),
            ));
        let key_note = if cloud.fresh {
            (k::CLOUD_KEY_FRESH, colors.gold)
        } else {
            (k::CLOUD_KEY_NOTE, colors.muted)
        };
        let key_note = text(3, t(key_note.0, cx), NOTE, key_note.1, window, cx);
        let key = ui::column()
            .gap(px(8.0))
            .child(self.cloud_field(cloud, Field::SyncKey, room, window, cx))
            .child(self.key_buttons(cloud, window, cx))
            .child(key_note);
        let message = cloud.message.as_ref();
        let message = message.map(|message| cloud_message(sheet, message, room, window, cx));
        let title = t(k::CLOUD_TITLE, cx).into();
        let body = ui::column()
            .p(px(SIDE))
            .gap(px(20.0))
            .child(ui::column().gap(px(8.0)).child(intro).child(private))
            .children(folder)
            .child(place)
            .child(key)
            .child(self.titles_choice(cloud, window, cx))
            .children(message)
            .child(self.cloud_buttons(cloud, window, cx));
        self.sheet_frame(sheet, title, (width, None), None, body, window, cx)
    }

    fn cloud_field(
        &self,
        cloud: &Cloud,
        field: Field,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let state = cloud.field(field);
        let focused = (state.read(cx).presentation().focus_handle()).is_focused(window);
        let wrong = matches!(&cloud.message, Some(Message::Wrong(wrong, _)) if *wrong == field);
        let edge = if wrong {
            colors.red
        } else if focused {
            colors.accent
        } else {
            colors.border
        };
        let name = t(field.name(), cx);
        // 祕密不會帶回畫面，要說明已經存好，才不會以為要重填。
        let stored = cloud.kept.is_some() && field.is_secret();
        let hint = match field {
            _ if stored => Some(k::CLOUD_STORED),
            Field::Region | Field::Prefix => Some(k::CLOUD_OPTIONAL),
            _ => None,
        };
        let input = Input::new(state)
            .id(field.id())
            .aria_label(name)
            .appearance(false)
            .focus_bordered(false)
            .px(px(0.0))
            .py(px(0.0))
            .h(px(24.0))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .text_color(colors.text);
        ui::column()
            .flex_none()
            .w(px(width))
            .gap(px(6.0))
            .child(
                ui::row()
                    // 有沒有補充說明，輸入框都要對齊。
                    .h(px(18.0))
                    .gap(px(8.0))
                    .child(label(name, 12.0, ui::SEMIBOLD, colors.secondary))
                    .children(
                        hint.map(|hint| label(t(hint, cx), 11.0, ui::REGULAR, colors.muted).cut()),
                    ),
            )
            .child(
                ui::row()
                    .w_full()
                    .h(px(FIELD))
                    .px(px(12.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(edge)
                    .bg(colors.surface_2)
                    .child(div().flex_1().min_w_0().child(input)),
            )
    }

    fn key_buttons(&self, cloud: &Cloud, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let has_key = cloud.kept.is_some() || !cloud.text(Field::SyncKey, cx).is_empty();
        let show = if cloud.shown {
            k::CLOUD_KEY_HIDE
        } else {
            k::CLOUD_KEY_SHOW
        };
        let make = small_button("cloud-key-new", t(k::CLOUD_KEY_NEW, cx), window, cx)
            .on_click(cx.listener(|this, _, window, cx| this.make_sync_key(window, cx)));
        let show = small_button("cloud-key-show", t(show, cx), window, cx)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_sync_key(window, cx)));
        ui::row()
            .gap(px(8.0))
            // 已經設定好的電腦不需要新的金鑰，換掉它會看不到其他電腦。
            .children((cloud.kept.is_none()).then_some(make))
            .children(has_key.then_some(show))
    }

    fn titles_choice(
        &self,
        cloud: &Cloud,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = palette(cx);
        let hot = Hot::new("cloud-titles", 0, window, cx);
        let name = t(k::CLOUD_TITLES, cx);
        hot.bind(ui::row())
            .role(Role::CheckBox)
            .aria_label(name)
            .aria_toggled(cloud.titles.into())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(cloud) = this.cloud_mut().filter(|cloud| !cloud.is_busy()) {
                    cloud.titles = !cloud.titles;
                    cx.notify();
                }
            }))
            .gap(px(8.0))
            .child(
                div()
                    .relative()
                    .child(ui::check(cloud.titles, 16.0, cx))
                    .children(hot.ring(2.0, cx)),
            )
            .child(label(name, 13.0, ui::MEDIUM, colors.secondary).cut())
    }

    fn cloud_buttons(
        &self,
        cloud: &Cloud,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ready = cloud.loaded && !cloud.is_busy() && !self.is_writing();
        let test = t(k::CLOUD_TEST, cx);
        let test = big_button("cloud-test", test, false, ready, window, cx)
            .on_click(cx.listener(|this, _, window, cx| this.check_cloud(false, window, cx)));
        let save = t(k::CLOUD_SAVE, cx);
        let save = big_button("cloud-save", save, true, ready, window, cx)
            .on_click(cx.listener(|this, _, window, cx| this.check_cloud(true, window, cx)));
        let mut left = Vec::new();
        if let Some(saved) = &cloud.saved {
            let name = if saved.paused {
                k::CLOUD_RESUME
            } else {
                k::CLOUD_PAUSE
            };
            let sync = small_button("cloud-sync", t(k::CLOUD_SYNC_NOW, cx), window, cx)
                .on_click(cx.listener(|this, _, window, cx| this.sync_cloud(false, window, cx)));
            let pause = small_button("cloud-pause", t(name, cx), window, cx)
                .on_click(cx.listener(|this, _, window, cx| this.pause_cloud(window, cx)));
            let name = if cloud.asked == Some(Doing::Leaving) {
                k::CLOUD_LEAVE_SURE
            } else {
                k::CLOUD_LEAVE
            };
            let leave = small_button("cloud-leave", t(name, cx), window, cx)
                .on_click(cx.listener(|this, _, window, cx| this.leave_cloud(window, cx)));
            left.extend([sync, pause, leave]);
        }
        if cloud.can_force {
            let force = small_button("cloud-force", t(k::CLOUD_FORCE, cx), window, cx)
                .on_click(cx.listener(|this, _, window, cx| this.sync_cloud(true, window, cx)));
            left.push(force);
        }
        ui::row()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap(px(12.0))
            .child(ui::row().flex_wrap().gap(px(8.0)).children(left))
            .child(ui::row().gap(px(10.0)).child(test).child(save))
    }
}

/// 表單裡的次要按鈕。
fn small_button(
    id: &'static str,
    name: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let colors = palette(cx);
    let hot = Hot::new(id, 140, window, cx);
    let tint = mix(colors.secondary, colors.accent, hot.t);
    hot.bind(ui::row())
        .role(Role::Button)
        .aria_label(name)
        .relative()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(mix(colors.border, colors.accent, hot.t))
        .bg(mix(colors.surface_1, colors.surface_hover, hot.t))
        .child(label(name, 12.5, ui::SEMIBOLD, tint))
        .children(hot.outer_ring(8.0, cx))
}

/// 結果的文字；第二個值是好、壞或只是說明。
fn describe(message: &Message, cx: &App) -> (String, Option<bool>) {
    let language = i18n::lang(cx);
    let text = |key| t(key, cx).to_string();
    match message {
        Message::Busy(doing) => {
            let key = match doing {
                Doing::Testing | Doing::Saving => k::CLOUD_TESTING,
                Doing::Syncing => k::CLOUD_SYNCING,
                Doing::Leaving => k::CLOUD_LEAVING,
            };
            (text(key), None)
        }
        Message::Wrong(field, reason) => {
            let (field, reason) = (text(field.name()), text(*reason));
            (m::cloud_wrong(language, field, reason), Some(false))
        }
        Message::Failed(step, error) => {
            let mut reason = text(explain(*step, error));
            if let Some(codes) = error.codes() {
                reason = format!("{reason} ({codes})");
            }
            let step = step.map(|step| text(step_name(step))).unwrap_or_default();
            (m::cloud_failed(language, reason, step), Some(false))
        }
        Message::Broken(error) => {
            let error = super::reason(error, language);
            (visible(&ui::one_line(error)), Some(false))
        }
        Message::Passed(true) => (text(k::CLOUD_PASSED_JOIN), Some(true)),
        Message::Passed(false) => (text(k::CLOUD_PASSED), Some(true)),
        Message::OtherKey => (text(k::CLOUD_OTHER_KEY), Some(false)),
        Message::Saved => (text(k::CLOUD_SYNCED), Some(true)),
    }
}

fn step_name(step: Step) -> Key {
    match step {
        Step::List => k::CLOUD_STEP_LIST,
        Step::Write | Step::ConditionalWrite => k::CLOUD_STEP_WRITE,
        Step::Read | Step::ReadUnchanged => k::CLOUD_STEP_READ,
        Step::Delete | Step::ConfirmDeleted => k::CLOUD_STEP_DELETE,
    }
}

/// 失敗的原因與怎麼處理。權限不足時，每個步驟缺的權限不同。
fn explain(step: Option<Step>, error: &cloud::Error) -> Key {
    use cloud::Kind;
    match (error.kind, step) {
        (Kind::Denied, Some(Step::List)) => k::CLOUD_DENIED_LIST,
        (Kind::Denied, Some(Step::Write | Step::ConditionalWrite)) => k::CLOUD_DENIED_WRITE,
        (Kind::Denied, Some(Step::Read | Step::ReadUnchanged)) => k::CLOUD_DENIED_READ,
        (Kind::Denied, Some(Step::Delete | Step::ConfirmDeleted)) => k::CLOUD_DENIED_DELETE,
        (Kind::Denied, None) => k::CLOUD_DENIED_LIST,
        (Kind::Offline, _) => k::CLOUD_OFFLINE,
        (Kind::Tls, _) => k::CLOUD_TLS,
        (Kind::BadCredentials, _) => k::CLOUD_BAD_CREDENTIALS,
        (Kind::NoBucket, _) => k::CLOUD_NO_BUCKET,
        (Kind::WrongRegion, _) => k::CLOUD_WRONG_REGION,
        (Kind::Clock, _) => k::CLOUD_CLOCK,
        (Kind::NotS3, _) => k::CLOUD_NOT_S3,
        (Kind::Throttled | Kind::Server, _) => k::CLOUD_SERVER,
        (Kind::Conflict | Kind::TooLarge | Kind::Inconsistent | Kind::Other, _) => k::CLOUD_REFUSED,
    }
}

fn cloud_message(
    sheet: &Sheet,
    message: &Message,
    room: f32,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let colors = palette(cx);
    let (text, good) = describe(message, cx);
    let (tint, ground, edge) = match good {
        Some(true) => {
            let green = color(0x31d0aa, 1.0);
            (colors.green, green.alpha(0.08), green.alpha(0.4))
        }
        Some(false) => {
            let red = color(0xff5c8a, 1.0);
            (colors.red, red.alpha(0.08), red.alpha(0.45))
        }
        None => (colors.secondary, colors.surface_1, colors.border),
    };
    let busy = matches!(message, Message::Busy(_));
    let line = Inline::plain(text.clone(), Default::default());
    let inner = room - 28.0 - if busy { 26.0 } else { 0.0 };
    let line = sheet.text(4, &line, RESULT, inner, tint, window, cx);
    ui::row()
        .id("cloud-message")
        .test_support()
        .role(Role::Status)
        .aria_label(SharedString::from(text))
        .px(px(13.0))
        .py(px(11.0))
        .gap(px(10.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(edge)
        .bg(ground)
        .when(busy, |row| {
            row.child(super::spin(icon("refresh", 16.0, colors.accent), 900))
        })
        .child(line)
}
