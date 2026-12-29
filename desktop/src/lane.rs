//! 在專用執行緒上讀資料庫。畫面等待 [`Pending`]，丟掉它就會停止查詢，所以換掉舊的
//! `Task` 就不會再收到過期的結果。

use futures::channel::oneshot;
use std::{
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    pin::Pin,
    sync::mpsc,
    task::{Context, Poll},
};
use token_usage_insights::reader::{Cancel, Connection, Reader};

type Job = Box<dyn FnOnce(&Result<Reader, String>) + Send>;

/// 一條執行緒與它自己的唯讀連線，依序執行查詢。
pub struct Lane {
    jobs: mpsc::Sender<Job>,
    database: PathBuf,
}

impl Lane {
    pub fn new(name: &str, database: PathBuf) -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        let path = database.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let mut reader = Err(String::new());
                for job in queue {
                    // 第一次啟動時資料庫可能還沒建立，使用中也可能被刪除重建。
                    if reader.as_ref().map_or(true, Reader::is_replaced) {
                        reader = Reader::open(&path);
                    }
                    // 一份報表出錯不可以讓後面的查詢都停擺。
                    let _ = catch_unwind(AssertUnwindSafe(|| job(&reader)));
                }
            })
            .expect("無法建立讀取執行緒");
        Self { jobs, database }
    }

    pub fn database(&self) -> &std::path::Path {
        &self.database
    }

    /// 讀同一個資料庫的另一條執行緒，給很慢的工作用，不讓報表等它。
    pub fn beside(&self, name: &str) -> Self {
        Self::new(name, self.database.clone())
    }

    pub fn read<T: Send + 'static>(
        &self,
        query: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static,
    ) -> Pending<T> {
        self.read_until(move |conn, _| query(conn))
    }

    /// SQLite 的查詢會自動停止；其他很慢的步驟要自己檢查 [`Cancel`]。
    pub fn read_until<T: Send + 'static>(
        &self,
        query: impl FnOnce(&Connection, &Cancel) -> Result<T, String> + Send + 'static,
    ) -> Pending<T> {
        let (reply, result) = oneshot::channel();
        let cancel = Cancel::default();
        let seen = cancel.clone();
        let job: Job = Box::new(move |reader| {
            if seen.is_cancelled() {
                return;
            }
            let answer = match reader {
                Ok(reader) => reader.read(&seen, |conn| query(conn, &seen)),
                Err(error) => Some(Err(error.clone())),
            };
            if let Some(answer) = answer {
                let _ = reply.send(answer);
            }
        });
        let _ = self.jobs.send(job);
        Pending { cancel, result }
    }
}

pub struct Pending<T> {
    cancel: Cancel,
    result: oneshot::Receiver<Result<T, String>>,
}

impl<T> Future for Pending<T> {
    type Output = Result<T, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.result)
            .poll(cx)
            .map(|reply| reply.unwrap_or_else(|_| Err("查詢沒有完成".to_string())))
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
