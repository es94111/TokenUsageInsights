//! 用簽名網址呼叫 S3：`rusty-s3` 只負責簽名，由 `reqwest` 送出，不會多加任何標頭。

use super::place::{is_loopback, Place};
use super::{Error, Got, Kind, Meta, Store, Tag, When};
use reqwest::header::{HeaderMap, DATE, ETAG, IF_MATCH, IF_NONE_MATCH, RETRY_AFTER};
use reqwest::{Response, StatusCode};
use rusty_s3::actions::ListObjectsV2;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// 也等於能容忍的時鐘誤差，因為過了這段時間伺服器就會拒絕。
const SIGNATURE_LIFETIME: Duration = Duration::from_secs(15 * 60);
/// 這麼久沒有回應就當作斷線。上傳時看不到進度，所以依大小再多等。
const STALL: Duration = Duration::from_secs(30);
/// 上傳至少要有這個速度（每秒位元組）。
const SLOWEST: u64 = 20_000;
/// 一個請求最多做這麼久。
const LONGEST: Duration = Duration::from_secs(60 * 60);
const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ERROR_BYTES: u64 = 64 * 1024;
/// 每頁 1,000 個。正常只有幾十個檔案，這裡只防止永遠讀不完。
const MAX_LIST_PAGES: usize = 500;

pub(crate) struct S3Store {
    bucket: Bucket,
    credentials: Credentials,
    client: reqwest::Client,
    /// 同步在自己的執行緒上做，所以不能從 tokio 的執行緒呼叫。
    runtime: tokio::runtime::Runtime,
    /// 第一次重試前等多久；測試會縮短。
    pub backoff: Duration,
    /// 背景工作會重試，「測試連線」有人在等，只試一次。
    pub attempts: u32,
    /// 多久沒有回應就放棄；測試會縮短。
    pub stall: Duration,
    pub stop: Stop,
}

impl S3Store {
    pub fn new(place: &Place, access_key: &str, secret_key: &str) -> Result<Self, Error> {
        let bucket = Bucket::new(
            place.endpoint.clone(),
            UrlStyle::Path,
            place.bucket.clone(),
            place.region.clone(),
        )
        .map_err(|_| Error::new(Kind::NotS3))?;
        let mut builder = reqwest::Client::builder()
            .user_agent("token-usage-insights")
            .https_only(!is_loopback(&place.endpoint))
            // 轉址代表區域或端點填錯；跟著走會把簽名網址交給別人。
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60));
        if is_loopback(&place.endpoint) {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(network)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::new(Kind::Other))?;
        let credentials = Credentials::new(access_key, secret_key);
        Ok(Self {
            bucket,
            credentials,
            client,
            runtime,
            backoff: Duration::from_millis(500),
            attempts: 4,
            stall: STALL,
            stop: Stop::default(),
        })
    }

    /// 送出並視情況重試。304 與 404 不算錯誤。
    fn send(
        &self,
        method: reqwest::Method,
        sign: impl Fn() -> Url,
        headers: &HeaderMap,
        body: &[u8],
        max: u64,
    ) -> Result<(StatusCode, HeaderMap, Vec<u8>), Error> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            // 每次重新簽名，等再久也不會過期。
            let request = self
                .client
                .request(method.clone(), sign())
                .headers(headers.clone())
                .timeout(LONGEST)
                .body(body.to_vec());
            // 上傳完才會有回應，所以依大小多等一些。
            let patience = self.stall + Duration::from_secs(body.len() as u64 / SLOWEST);
            let work = async {
                let response = in_time(patience, request.send()).await?;
                read(response, max, self.stall).await
            };
            let result = self.runtime.block_on(async {
                tokio::select! {
                    result = work => result,
                    () = stopped(&self.stop) => Err((Error::new(Kind::Offline), Retry::Never)),
                }
            });
            let (error, retry) = match result {
                Ok(done) => return Ok(done),
                Err((error, retry)) => (error, retry),
            };
            if attempt >= self.attempts || !error.is_temporary() || is_stopped(&self.stop) {
                return Err(error);
            }
            let wait = match retry {
                Retry::Never => return Err(error),
                Retry::After(wait) => wait,
                Retry::Soon => self.jitter(attempt),
            };
            let _ = (self.runtime)
                .block_on(async { tokio::time::timeout(wait, stopped(&self.stop)).await });
        }
    }

    /// 在上限內隨機等待，多台電腦才不會同時重試。
    fn jitter(&self, attempt: u32) -> Duration {
        let limit = (self.backoff * 2u32.pow(attempt)).min(Duration::from_secs(20));
        let mut random = [0u8; 4];
        let _ = getrandom::fill(&mut random);
        limit.mul_f64(f64::from(u32::from_le_bytes(random)) / f64::from(u32::MAX))
    }
}

/// 看板要關閉時設為 `true`，進行中的請求與等待會馬上結束。
pub(crate) type Stop = Arc<AtomicBool>;

fn is_stopped(stop: &Stop) -> bool {
    stop.load(Ordering::Relaxed)
}

async fn stopped(stop: &Stop) {
    while !is_stopped(stop) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 暫時的問題什麼時候再試。
enum Retry {
    Soon,
    After(Duration),
    /// 已經等到逾時。馬上再試多半也一樣，留給下一輪。
    Never,
}

type Failure = (Error, Retry);

/// `reqwest::Error` 會印出含簽章的網址，所以只看它的種類。
fn network(error: reqwest::Error) -> Failure {
    let mut source: Option<&dyn std::error::Error> = std::error::Error::source(&error);
    let mut untrusted = false;
    while let Some(inner) = source {
        untrusted |= is_untrusted(&inner.to_string());
        source = inner.source();
    }
    let kind = if untrusted { Kind::Tls } else { Kind::Offline };
    (Error::new(kind), Retry::Soon)
}

/// 只有憑證的問題才算。連線中途斷掉時，訊息裡也會有「TLS」，那種重試就好。
fn is_untrusted(text: &str) -> bool {
    text.contains("certificate") || text.contains("UnknownIssuer")
}

async fn in_time<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, reqwest::Error>>,
) -> Result<T, Failure> {
    match tokio::time::timeout(limit, work).await {
        Ok(done) => done.map_err(network),
        Err(_) => Err((Error::new(Kind::Offline), Retry::Never)),
    }
}

impl From<Failure> for Error {
    fn from((error, _): Failure) -> Self {
        error
    }
}

async fn read(
    response: Response,
    max: u64,
    stall: Duration,
) -> Result<(StatusCode, HeaderMap, Vec<u8>), Failure> {
    let status = response.status();
    let headers = response.headers().clone();
    let usable = status.is_success() || status == StatusCode::NOT_MODIFIED;
    let body = capped(response, if usable { max } else { MAX_ERROR_BYTES }, stall).await?;
    if usable {
        return Ok((status, headers, body));
    }
    let text = String::from_utf8_lossy(&body);
    let code = element(&text, "Code");
    if status == StatusCode::NOT_FOUND && code.as_deref() != Some("NoSuchBucket") {
        return Ok((status, headers, Vec::new()));
    }
    let kind = classify(status, code.as_deref(), clock_error(&headers));
    let request_id = headers
        .get("x-amz-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| element(&text, "RequestId"));
    let wait = headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse().ok())
        .map_or(Retry::Soon, |seconds: u64| {
            Retry::After(Duration::from_secs(seconds.min(60)))
        });
    let error = Error {
        kind,
        status: Some(status.as_u16()),
        code,
        request_id,
    };
    Err((error, wait))
}

async fn capped(mut response: Response, max: u64, stall: Duration) -> Result<Vec<u8>, Failure> {
    let too_large = || (Error::new(Kind::TooLarge), Retry::Never);
    if response.content_length().is_some_and(|length| length > max) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = in_time(stall, response.chunk()).await? {
        if (body.len() + chunk.len()) as u64 > max {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// 只取簡短的代碼。S3 的錯誤內容可能重複存取金鑰與簽章。
fn element(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let value = &xml[start..start + xml[start..].find('<')?];
    (value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
    .then(|| value.to_string())
}

fn clock_error(headers: &HeaderMap) -> Option<i64> {
    let date = headers.get(DATE)?.to_str().ok()?;
    let server = chrono::DateTime::parse_from_rfc2822(date).ok()?;
    Some((chrono::Utc::now() - server.to_utc()).num_seconds().abs())
}

fn classify(status: StatusCode, code: Option<&str>, clock_error: Option<i64>) -> Kind {
    match (status.as_u16(), code.unwrap_or_default()) {
        (_, "RequestTimeTooSkewed") => Kind::Clock,
        // 簽名過期時，伺服器只會說 AccessDenied。
        (400 | 403, _) if clock_error.is_some_and(|seconds| seconds > 300) => Kind::Clock,
        (_, "InvalidAccessKeyId" | "SignatureDoesNotMatch" | "InvalidToken" | "ExpiredToken") => {
            Kind::BadCredentials
        }
        (_, "NoSuchBucket") => Kind::NoBucket,
        (301 | 302 | 307 | 308, _) => Kind::WrongRegion,
        (
            _,
            "AuthorizationHeaderMalformed"
            | "AuthorizationQueryParametersError"
            | "PermanentRedirect",
        ) => Kind::WrongRegion,
        (412, _) => Kind::Conflict,
        // 剛好有另一個寫入正在進行，這次沒有寫進去。再試一次就會知道結果。
        (409, _) => Kind::Server,
        (429, _) | (_, "SlowDown") => Kind::Throttled,
        (401 | 403, _) => Kind::Denied,
        (501, _) => Kind::Other,
        (408, _) | (_, "RequestTimeout") | (500.., _) => Kind::Server,
        _ => Kind::Other,
    }
}

/// 空的名稱或 `a/../b` 會指到別的物件，甚至整個 bucket。
fn safe(key: &str) -> Result<&str, Error> {
    let fine = !key.is_empty()
        && key
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    fine.then_some(key).ok_or_else(|| Error::new(Kind::Other))
}

fn tag(headers: &HeaderMap) -> Tag {
    Tag(headers
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string())
}

fn header_map(pairs: &[(reqwest::header::HeaderName, String)]) -> HeaderMap {
    pairs
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), value.parse().ok()?)))
        .collect()
}

impl Store for S3Store {
    fn list(&self, prefix: &str) -> Result<Vec<Meta>, Error> {
        let mut found = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let sign = || {
                let mut action = self.bucket.list_objects_v2(Some(&self.credentials));
                action.with_prefix(prefix);
                if let Some(token) = &next {
                    action.with_continuation_token(token.as_str());
                }
                action.sign(SIGNATURE_LIFETIME)
            };
            let (status, _, body) = self.send(
                reqwest::Method::GET,
                sign,
                &HeaderMap::new(),
                &[],
                MAX_LIST_BYTES,
            )?;
            // 真的沒有 bucket 時會有代碼；只有 404 的多半是一般網站。
            if status == StatusCode::NOT_FOUND {
                return Err(Error::new(Kind::NotS3));
            }
            let unreadable = || Error::new(Kind::NotS3);
            let text = std::str::from_utf8(&body).map_err(|_| unreadable())?;
            let page = ListObjectsV2::parse_response(text).map_err(|_| unreadable())?;
            found.extend(page.contents.into_iter().map(|object| Meta {
                key: object.key,
                tag: Tag(object.etag.unwrap_or_default()),
                size: object.size.unwrap_or(0),
            }));
            match page.next_continuation_token {
                Some(token) => next = Some(token),
                None => return Ok(found),
            }
        }
        Err(Error::new(Kind::TooLarge))
    }

    fn get(&self, key: &str, max: u64, known: Option<&Tag>) -> Result<Got, Error> {
        let key = safe(key)?;
        let headers: Vec<_> = known
            .map(|tag| (IF_NONE_MATCH, tag.0.clone()))
            .into_iter()
            .collect();
        let sign = || {
            let mut action = self.bucket.get_object(Some(&self.credentials), key);
            for (name, value) in &headers {
                action
                    .headers_mut()
                    .insert(name.as_str().to_string(), value.clone());
            }
            action.sign(SIGNATURE_LIFETIME)
        };
        let (status, answer, body) =
            self.send(reqwest::Method::GET, sign, &header_map(&headers), &[], max)?;
        Ok(match status {
            StatusCode::NOT_MODIFIED => Got::Unchanged,
            StatusCode::NOT_FOUND => Got::Missing,
            _ => Got::Body(body, tag(&answer)),
        })
    }

    fn put(&self, key: &str, body: &[u8], when: &When) -> Result<Tag, Error> {
        let key = safe(key)?;
        let headers: Vec<_> = match when {
            When::Always => Vec::new(),
            When::Absent => vec![(IF_NONE_MATCH, "*".to_string())],
            When::Matches(tag) => vec![(IF_MATCH, tag.0.clone())],
        };
        let sign = || {
            let mut action = self.bucket.put_object(Some(&self.credentials), key);
            for (name, value) in &headers {
                action
                    .headers_mut()
                    .insert(name.as_str().to_string(), value.clone());
            }
            action.sign(SIGNATURE_LIFETIME)
        };
        let (status, answer, _) = self.send(
            reqwest::Method::PUT,
            sign,
            &header_map(&headers),
            body,
            MAX_ERROR_BYTES,
        )?;
        match (status, when) {
            // 用了 `If-Match` 而物件已經不在時，AWS 回 404。
            (StatusCode::NOT_FOUND, When::Matches(_)) => Err(Error::new(Kind::Conflict)),
            (StatusCode::NOT_FOUND, _) => Err(Error::new(Kind::NoBucket)),
            _ => Ok(tag(&answer)),
        }
    }

    fn delete(&self, key: &str) -> Result<(), Error> {
        let key = safe(key)?;
        let sign = || {
            self.bucket
                .delete_object(Some(&self.credentials), key)
                .sign(SIGNATURE_LIFETIME)
        };
        self.send(
            reqwest::Method::DELETE,
            sign,
            &HeaderMap::new(),
            &[],
            MAX_ERROR_BYTES,
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_connection_is_not_a_bad_certificate() {
        assert!(!is_untrusted(
            "peer closed connection without sending TLS close_notify"
        ));
        assert!(is_untrusted("invalid peer certificate: UnknownIssuer"));
        assert!(is_untrusted("invalid peer certificate: Expired"));
    }

    #[test]
    fn a_write_in_progress_is_tried_again() {
        let kind = |status: u16, code| classify(StatusCode::from_u16(status).unwrap(), code, None);
        let busy = kind(409, Some("ConditionalRequestConflict"));
        assert!(Error::new(busy).is_temporary());
        assert_eq!(kind(412, Some("PreconditionFailed")), Kind::Conflict);
    }
}
