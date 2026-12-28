//! 看板在背景收到新的用量時，自動更新畫面。
//!
//! 使用者正在選東西或讀取其他報表時先不更新，之後再比對一次。

use super::Panel;
use crate::{
    calc::time,
    lane::{Lane, Pending},
    report::Period,
};
use chrono::NaiveDate;
use gpui_kit::{Context, Task};
use std::time::{Duration, Instant};
use token_usage_insights::reports::{self, Version};

const EVERY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Follow {
    seen: Option<Version>,
    /// 正在為了新的用量重新讀取，不需要顯示載入中。
    pub quietly: bool,
    started: Option<Instant>,
    /// 上一次更新花了多久。
    cost: Duration,
    /// 資料庫很大時第一次檢查要讀一兩秒，不可以讓報表等它。
    lane: Option<Lane>,
    task: Option<Task<()>>,
}

/// 資料的版本，以及最近一個有資料的日期。
type Found = (Version, Option<NaiveDate>);

impl Panel {
    /// 要在第一次讀取報表之前呼叫，之後的每個改變才不會漏掉。
    pub(super) fn start_following(&mut self, cx: &mut Context<Self>) {
        self.follow.lane = Some(self.lane.beside("follow"));
        let first = self.check_version();
        self.follow.task = Some(cx.spawn(async move |this, cx| {
            let first = first.await;
            let kept = this.update(cx, |this, _| {
                this.follow.seen = first.ok().map(|found| found.0);
            });
            if kept.is_err() {
                return;
            }
            loop {
                let wait = this.read_with(cx, |this, _| EVERY.max(this.follow.cost * 10));
                let Ok(wait) = wait else { return };
                cx.background_executor().timer(wait).await;
                let check = this.read_with(cx, |this, _| {
                    this.can_refresh().then(|| this.check_version())
                });
                let found = match check {
                    Ok(Some(check)) => check.await,
                    Ok(None) => continue,
                    Err(_) => return,
                };
                // 暫時讀不到時保留原本的畫面，下次再試。
                let Ok(found) = found else { continue };
                if this
                    .update(cx, |this, cx| this.catch_up(found, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    /// 自動刷新開著時由它負責更新。
    fn can_refresh(&self) -> bool {
        !self.is_loading() && self.popup.is_none() && !self.live.is_on()
    }

    fn check_version(&self) -> Pending<Found> {
        let (seen, query) = (self.follow.seen.clone(), self.wanted.clone());
        let lane = self.follow.lane.as_ref().unwrap_or(&self.lane);
        lane.read(move |conn| {
            let version = reports::version(conn, seen.as_ref())?;
            let same = seen.is_some_and(|seen| seen.is_same(&version));
            let latest = if same || !query.period.is_day() {
                None
            } else {
                let known = reports::dates(conn, &query.agent, &query.device)?;
                known.iter().find_map(|day| time::date(day))
            };
            Ok((version, latest))
        })
    }

    fn catch_up(&mut self, (version, latest): Found, cx: &mut Context<Self>) {
        let same = (self.follow.seen.as_ref()).is_some_and(|seen| seen.is_same(&version));
        // 檢查期間使用者可能換了報表，留著舊的版本，下次才會再比對。
        if !same && !self.can_refresh() {
            return;
        }
        self.follow.seen = Some(version);
        if same {
            return;
        }
        // 原本就停在最新的一天，而且沒有在找東西時，跟著換到新的一天。
        let next = latest.filter(|_| self.is_on_the_latest_day());
        match next.map(|day| Period::Day(Some(day))) {
            Some(day) if day != self.wanted.period => self.show_period(day, cx),
            _ => {
                self.fetch(cx);
                self.follow.quietly = true;
                self.follow.started = Some(cx.background_executor().now());
            }
        }
    }

    fn is_on_the_latest_day(&self) -> bool {
        let Some(page) = &self.page else { return true };
        let latest = page.known.iter().find_map(|day| time::date(day));
        page.query.period == Period::Day(latest) && !self.day.is_filtered()
    }

    /// 讀取結束。回傳這一次是不是自動更新。
    pub(super) fn followed(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(started) = self.follow.started.take() {
            self.follow.cost = cx.background_executor().now() - started;
        }
        std::mem::take(&mut self.follow.quietly)
    }
}
