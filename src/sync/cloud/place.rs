//! 使用者填寫的位置。送出任何請求之前先檢查。

use std::net::IpAddr;
use url::{Host, Url};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Place {
    pub endpoint: Url,
    pub region: String,
    pub bucket: String,
    /// 空的，或以 `/` 結尾。
    pub prefix: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    EndpointFormat,
    NeedsHttps,
    CredentialsInUrl,
    EndpointHasPath,
    BucketInEndpoint,
    BucketName,
    Prefix,
    PrefixTooLong,
}

pub fn is_loopback(endpoint: &Url) -> bool {
    match endpoint.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        // `localhost` 是名稱，可能被導到別的地方，所以不算。
        _ => false,
    }
}

impl Place {
    /// 區域和留空時推算的相同。這時不必存下來，換了端點才會重新推算。
    pub fn has_default_region(&self) -> bool {
        let host = self.endpoint.host_str().unwrap_or_default();
        self.region == default_region(host)
    }

    pub fn parse(
        endpoint: &str,
        region: &str,
        bucket: &str,
        prefix: &str,
    ) -> Result<Self, Invalid> {
        let endpoint = endpoint.trim();
        // 不小心貼上的帳密或查詢字串不可以進到設定檔。
        let url = Url::parse(endpoint).map_err(|_| Invalid::EndpointFormat)?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Invalid::CredentialsInUrl);
        }
        match url.scheme() {
            "https" => {}
            "http" if is_loopback(&url) => {}
            "http" => return Err(Invalid::NeedsHttps),
            _ => return Err(Invalid::EndpointFormat),
        }
        let host = url.host_str().ok_or(Invalid::EndpointFormat)?.to_string();
        let bucket = bucket.trim();
        if !valid_bucket(bucket) {
            return Err(Invalid::BucketName);
        }
        if url.path().trim_matches('/') == bucket || has_bucket(&host, bucket) {
            return Err(Invalid::BucketInEndpoint);
        }
        if url.path() != "/" {
            return Err(Invalid::EndpointHasPath);
        }
        let prefix = prefix.trim().trim_matches('/');
        let valid_prefix = prefix.is_empty()
            || prefix.split('/').all(|part| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            });
        if !valid_prefix {
            return Err(Invalid::Prefix);
        }
        if prefix.len() > MAX_PREFIX {
            return Err(Invalid::PrefixTooLong);
        }
        let region = match region.trim() {
            "" => default_region(&host),
            region => region.to_string(),
        };
        Ok(Self {
            endpoint: url,
            region,
            bucket: bucket.to_string(),
            prefix: if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            },
        })
    }
}

/// 物件名稱最多 1,024 個位元組，後面還要接自己的路徑。
const MAX_PREFIX: usize = 200;

/// 端點是不是 `<bucket>.s3.example.com` 這種寫法。自架的服務可能剛好同名，例如
/// `minio.example.com` 與 bucket `minio`，那不算。
fn has_bucket(host: &str, bucket: &str) -> bool {
    let rest = host
        .strip_prefix(bucket)
        .and_then(|rest| rest.strip_prefix('.'));
    rest.is_some_and(|rest| {
        rest.starts_with("s3.")
            || rest.starts_with("s3-")
            || rest.ends_with(".r2.cloudflarestorage.com")
    })
}

/// AWS、MEGA S4 與 Backblaze B2 的端點都是 `s3.<區域>.<服務>`。
fn default_region(host: &str) -> String {
    if host.ends_with(".r2.cloudflarestorage.com") {
        return "auto".into();
    }
    // MEGA S4 的端點不一定接受自己的代號，但每個可用的端點都接受這個值（2026-12 實測）。
    if host.ends_with(".megas4.com") {
        return "us-east-1".into();
    }
    let labels: Vec<&str> = host.split('.').collect();
    match labels.as_slice() {
        ["s3", region, _, _] if host.parse::<IpAddr>().is_err() => region.to_string(),
        _ => "us-east-1".into(),
    }
}

/// 各家共同接受的寫法。不收 `.`，它在部分服務會和 HTTPS 憑證衝突。
fn valid_bucket(name: &str) -> bool {
    let bytes = name.as_bytes();
    (3..=63).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && bytes[0] != b'-'
        && bytes[bytes.len() - 1] != b'-'
        && !["xn--", "sthree-", "amzn-s3-demo-"]
            .iter()
            .any(|p| name.starts_with(p))
        && !["-s3alias", "--ol-s3", "--x-s3", "--table-s3"]
            .iter()
            .any(|s| name.ends_with(s))
}
