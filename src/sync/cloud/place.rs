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
        if url.path().trim_matches('/') == bucket || host.starts_with(&format!("{bucket}.")) {
            return Err(Invalid::BucketInEndpoint);
        }
        if url.path() != "/" {
            return Err(Invalid::EndpointHasPath);
        }
        let prefix = prefix.trim().trim_matches('/');
        let valid_prefix = prefix.is_empty()
            || (prefix.len() <= 200
                && prefix.split('/').all(|part| {
                    !part.is_empty()
                        && part != "."
                        && part != ".."
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                }));
        if !valid_prefix {
            return Err(Invalid::Prefix);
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
