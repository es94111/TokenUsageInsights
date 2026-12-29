//! 上傳前的加密：XChaCha20-Poly1305，並綁定物件名稱，檔案被對調或改名都打不開。
//!
//! `"TUISYNC2" | 類型 (1) | 金鑰代號 (8) | nonce (24) | 密文 | 驗證碼 (16)`

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"TUISYNC2";
const HEADER: usize = 8 + 1 + 8 + 24;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_PREFIX: &str = "TUI1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum Type {
    Manifest = 1,
    Part = 2,
}

/// 輸入的同步金鑰不能用的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyProblem {
    NotAKey,
    Incomplete,
    Typo,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum OpenError {
    NotOurs,
    OtherKey,
    /// 內容被改過，或放在別的名稱底下。
    Rejected,
}

/// 所有電腦共用的 256-bit 金鑰。刻意沒有 `Debug`、`Clone` 與 `Serialize`。
pub struct SyncKey(Zeroizing<[u8; 32]>);

impl SyncKey {
    /// 只在使用者按下「產生」時呼叫。
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *key).expect("系統的亂數來源");
        Self(key)
    }

    /// 公開的代號，可以和 [`super::Report::key_ids`] 比對。
    pub fn id(&self) -> String {
        Keys::new(self).id()
    }

    /// 32 個位元組的金鑰加 2 個檢查位元組，寫成每五個字一組的 Crockford base32。
    pub fn to_code(&self) -> Zeroizing<String> {
        let mut bytes = Zeroizing::new(self.0.to_vec());
        bytes.extend_from_slice(&Sha256::digest(*self.0)[..2]);
        let mut code = Zeroizing::new(String::from(CODE_PREFIX));
        for index in 0..(bytes.len() * 8).div_ceil(5) {
            if index % 5 == 0 {
                code.push('-');
            }
            let value = (0..5).fold(0u8, |value, offset| {
                let bit = index * 5 + offset;
                let set = bytes
                    .get(bit / 8)
                    .is_some_and(|byte| byte >> (7 - bit % 8) & 1 == 1);
                value << 1 | u8::from(set)
            });
            code.push(ALPHABET[value as usize] as char);
        }
        code
    }

    /// 大小寫、空白、`O` 與 `0`、`I` 與 `1` 都可以混用；打錯字會被檢查碼擋下。
    pub fn from_code(code: &str) -> Result<Self, KeyProblem> {
        let clean = Zeroizing::new(
            code.chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .map(|c| match c.to_ascii_uppercase() {
                    'O' => '0',
                    'I' | 'L' => '1',
                    other => other,
                })
                .collect::<String>(),
        );
        // `TUI1` 的 `I` 也換成了 `1`。
        let digits = clean.strip_prefix("TU11").ok_or(KeyProblem::NotAKey)?;
        let mut bytes = Zeroizing::new(vec![0u8; 34]);
        if digits.len() != 55 {
            return Err(KeyProblem::Incomplete);
        }
        for (index, digit) in digits.bytes().enumerate() {
            let value = ALPHABET
                .iter()
                .position(|c| *c == digit)
                .ok_or(KeyProblem::Typo)?;
            for offset in 0..5 {
                let bit = index * 5 + offset;
                if value >> (4 - offset) & 1 == 1 && bit < 272 {
                    bytes[bit / 8] |= 1 << (7 - bit % 8);
                }
            }
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&bytes[..32]);
        if Sha256::digest(*key)[..2] != bytes[32..] {
            return Err(KeyProblem::Typo);
        }
        Ok(Self(key))
    }
}

/// 由同步金鑰推導，每種用途各一把。
pub(crate) struct Keys {
    id: [u8; 8],
    names: Zeroizing<[u8; 32]>,
    manifest: XChaCha20Poly1305,
    part: XChaCha20Poly1305,
}

impl Keys {
    pub fn new(key: &SyncKey) -> Self {
        // 同步金鑰本來就是亂數，不需要給密碼用的慢速雜湊。
        let hkdf = Hkdf::<Sha256>::new(Some(b"token-usage-insights sync v2"), &*key.0);
        let derive = |label: &str| {
            let mut out = Zeroizing::new([0u8; 32]);
            hkdf.expand(label.as_bytes(), &mut *out).expect("長度固定");
            out
        };
        let cipher =
            |label: &str| XChaCha20Poly1305::new_from_slice(&*derive(label)).expect("長度固定");
        let mut id = [0u8; 8];
        id.copy_from_slice(&derive("key id")[..8]);
        Self {
            id,
            names: derive("names"),
            manifest: cipher("manifest"),
            part: cipher("part"),
        }
    }

    /// 公開的代號，放在物件名稱裡，用來分辨資料屬於哪一把金鑰。
    pub fn id(&self) -> String {
        hex::encode(self.id)
    }

    /// 裝置 ID 是 UUIDv7，會透露建立時間，所以不直接當成名稱。
    pub fn device_tag(&self, device_id: &str) -> String {
        let mut out = [0u8; 16];
        Hkdf::<Sha256>::new(None, &*self.names)
            .expand(device_id.as_bytes(), &mut out)
            .expect("長度固定");
        hex::encode(out)
    }

    fn cipher(&self, kind: Type) -> &XChaCha20Poly1305 {
        match kind {
            Type::Manifest => &self.manifest,
            Type::Part => &self.part,
        }
    }

    pub fn seal(&self, kind: Type, object_key: &str, plain: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + plain.len() + 16);
        out.extend_from_slice(MAGIC);
        out.push(kind as u8);
        out.extend_from_slice(&self.id);
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).expect("系統的亂數來源");
        out.extend_from_slice(&nonce);
        let aad = [&out[..HEADER], object_key.as_bytes()].concat();
        let sealed = self
            .cipher(kind)
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plain,
                    aad: &aad,
                },
            )
            .expect("遠小於長度上限");
        out.extend_from_slice(&sealed);
        out
    }

    pub fn open(&self, kind: Type, object_key: &str, sealed: &[u8]) -> Result<Vec<u8>, OpenError> {
        if sealed.len() < HEADER + 16 || &sealed[..8] != MAGIC || sealed[8] != kind as u8 {
            return Err(OpenError::NotOurs);
        }
        if sealed[9..17] != self.id {
            return Err(OpenError::OtherKey);
        }
        let mut nonce = [0u8; 24];
        nonce.copy_from_slice(&sealed[17..HEADER]);
        let aad = [&sealed[..HEADER], object_key.as_bytes()].concat();
        self.cipher(kind)
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &sealed[HEADER..],
                    aad: &aad,
                },
            )
            .map_err(|_| OpenError::Rejected)
    }
}

pub(crate) fn random_name() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("系統的亂數來源");
    hex::encode(bytes)
}
