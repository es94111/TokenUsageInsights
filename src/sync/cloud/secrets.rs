//! 存取金鑰與同步金鑰，放在 macOS 的登入鑰匙圈，所有祕密合成一個項目。
//!
//! 面板寫入，看板在背景讀取。macOS 除了項目自己的允許清單，還會記住是哪個簽章建立的，
//! 其他簽章一律要人輸入密碼。面板與看板的簽章不同，看板每次更新後也會改變，所以兩邊都
//! 透過系統的 `security` 工具存取，建立與讀取的才會是同一個程式。
//!
//! 同一位使用者的其他程式也能用這個工具讀取。內容在磁碟與備份裡仍然是加密的，登入後才能讀。

use serde::{Deserialize, Serialize};
use std::path::Path;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// 刻意沒有 `Debug`，才不會不小心印出來。
#[derive(Clone, Deserialize, Serialize, Zeroize, ZeroizeOnDrop)]
pub struct Secrets {
    pub access_key_id: String,
    pub secret_access_key: String,
    /// [`super::SyncKey::to_code`] 的寫法。
    pub sync_key: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Problem {
    /// 鑰匙圈鎖住或拒絕存取，要由人處理。
    NeedsPerson,
    /// 這個系統還沒有支援。不可以默默改存成明文檔案。
    Unsupported,
    Damaged,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NeedsPerson => {
                "無法讀取鑰匙圈裡的 S3 金鑰，請解鎖登入鑰匙圈，或在面板重新儲存設定"
            }
            Self::Unsupported => "目前只有 macOS 可以儲存 S3 的金鑰",
            Self::Damaged => "鑰匙圈裡的 S3 金鑰已經損壞，請在面板重新輸入",
        })
    }
}

/// 每個資料資料夾各有一份，測試或另一個資料庫不會用到正式的金鑰。
fn account(folder: &Path) -> String {
    use sha2::{Digest, Sha256};
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.into());
    let digest = Sha256::digest(folder.to_string_lossy().as_bytes());
    format!("s3-{}", &hex::encode(digest)[..16])
}

pub fn load(folder: &Path) -> Result<Option<Secrets>, Problem> {
    let Some(content) = keychain::read(&account(folder))? else {
        return Ok(None);
    };
    serde_json::from_slice(&content)
        .map(Some)
        .map_err(|_| Problem::Damaged)
}

pub fn save(folder: &Path, secrets: &Secrets) -> Result<(), Problem> {
    let content = Zeroizing::new(serde_json::to_vec(secrets).map_err(|_| Problem::Damaged)?);
    keychain::write(&account(folder), &content)
}

pub fn delete(folder: &Path) -> Result<(), Problem> {
    keychain::delete(&account(folder))
}

/// 背景程式不可以突然跳出系統視窗；讀不到就回報，由人到面板處理。
pub fn never_ask() {
    keychain::never_ask();
}

/// 測試不碰真的鑰匙圈。
#[cfg(test)]
mod keychain {
    use super::{Problem, Zeroizing};
    use std::collections::HashMap;
    use std::sync::Mutex;

    static ITEMS: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

    pub fn read(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Problem> {
        let items = ITEMS.lock().unwrap();
        let found = items.as_ref().and_then(|items| items.get(account));
        Ok(found.cloned().map(Zeroizing::new))
    }

    pub fn write(account: &str, content: &[u8]) -> Result<(), Problem> {
        let mut items = ITEMS.lock().unwrap();
        (items.get_or_insert_default()).insert(account.into(), content.to_vec());
        Ok(())
    }

    pub fn delete(account: &str) -> Result<(), Problem> {
        ITEMS
            .lock()
            .unwrap()
            .get_or_insert_default()
            .remove(account);
        Ok(())
    }

    pub fn never_ask() {}
}

#[cfg(all(not(test), not(target_os = "macos")))]
mod keychain {
    use super::{Problem, Zeroizing};

    pub fn read(_: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Problem> {
        Err(Problem::Unsupported)
    }

    pub fn write(_: &str, _: &[u8]) -> Result<(), Problem> {
        Err(Problem::Unsupported)
    }

    pub fn delete(_: &str) -> Result<(), Problem> {
        Err(Problem::Unsupported)
    }

    pub fn never_ask() {}
}

#[cfg(all(not(test), target_os = "macos"))]
mod keychain {
    use super::{Problem, Zeroizing};
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use std::ffi::{c_char, c_void, CString};
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};

    const TOOL: &str = "/usr/bin/security";
    const SERVICE: &str = "token-usage-insights s3";
    /// v1.15.0 的面板直接用自己的簽章建立，其他程式讀不到。
    const LEGACY: &str = "token-usage-insights sync";
    /// `security` 找不到項目時的結束碼。
    const TOOL_NOT_FOUND: i32 = 44;
    /// 平常不到一秒。超過就是在等人回答，背景程式不可以一直等。
    const TOOL_LIMIT: Duration = Duration::from_secs(20);
    /// 開發與測試時改用另一個鑰匙圈檔案，不碰登入鑰匙圈。
    const OVERRIDE: &str = "TOKEN_USAGE_INSIGHTS_KEYCHAIN";
    const NOT_FOUND: i32 = -25300;
    const UNLOCKED: u32 = 1;

    type Ref = *const c_void;

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainOpen(path: *const c_char, keychain: *mut Ref) -> i32;
        fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> i32;
        fn SecKeychainGetStatus(keychain: Ref, status: *mut u32) -> i32;
        fn SecKeychainUnlock(
            keychain: Ref,
            length: u32,
            password: *const c_void,
            use_password: u8,
        ) -> i32;
        fn SecKeychainFindGenericPassword(
            keychain: Ref,
            service_length: u32,
            service: *const c_char,
            account_length: u32,
            account: *const c_char,
            length: *mut u32,
            data: *mut *mut c_void,
            item: *mut Ref,
        ) -> i32;
        fn SecKeychainItemFreeContent(attributes: *const c_void, data: *mut c_void) -> i32;
        fn SecKeychainItemDelete(item: Ref) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(value: Ref);
    }

    /// 離開範圍時釋放的 CoreFoundation 物件。
    struct Owned(Ref);

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: 由 Create 或 Copy 開頭的函式取得，只在這裡釋放一次。
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn check(status: i32) -> Result<(), Problem> {
        (status == 0).then_some(()).ok_or(Problem::NeedsPerson)
    }

    /// 已經解鎖的鑰匙圈。沒有指定時是空的，代表預設的登入鑰匙圈。
    ///
    /// 鎖住時可能回答「找不到」，寫入也會做到一半才失敗，所以先確認。面板會請使用者解鎖，
    /// 背景程式則直接失敗。
    fn keychain() -> Result<Owned, Problem> {
        let mut keychain = Owned(null());
        if let Some(path) = std::env::var_os(OVERRIDE) {
            let path = CString::new(path.into_encoded_bytes()).map_err(|_| Problem::NeedsPerson)?;
            // SAFETY: 路徑以 NUL 結尾，結果由 `Owned` 釋放。
            check(unsafe { SecKeychainOpen(path.as_ptr(), &mut keychain.0) })?;
        }
        let mut status = 0;
        // SAFETY: 空的鑰匙圈代表預設值；沒有提供密碼，由系統詢問使用者。
        unsafe {
            check(SecKeychainGetStatus(keychain.0, &mut status))?;
            if status & UNLOCKED == 0 {
                check(SecKeychainUnlock(keychain.0, 0, null(), 0))?;
            }
        }
        Ok(keychain)
    }

    fn find_legacy(
        keychain: &Owned,
        account: &str,
        content: Option<&mut Option<Zeroizing<Vec<u8>>>>,
    ) -> Result<Option<Owned>, Problem> {
        let (mut length, mut data, mut item) = (0u32, null_mut(), null());
        let wants = content.is_some();
        // SAFETY: 長度都對應到字串本身；`data` 用完後以指定的函式釋放。
        unsafe {
            let status = SecKeychainFindGenericPassword(
                keychain.0,
                LEGACY.len() as u32,
                LEGACY.as_ptr().cast(),
                account.len() as u32,
                account.as_ptr().cast(),
                if wants { &mut length } else { null_mut() },
                if wants { &mut data } else { null_mut() },
                &mut item,
            );
            if status == NOT_FOUND {
                return Ok(None);
            }
            check(status)?;
            if let Some(content) = content {
                if !data.is_null() {
                    let bytes = std::slice::from_raw_parts_mut(data.cast::<u8>(), length as usize);
                    *content = Some(Zeroizing::new(bytes.to_vec()));
                    zeroize::Zeroize::zeroize(bytes);
                    SecKeychainItemFreeContent(null(), data);
                }
            }
        }
        Ok(Some(Owned(item)))
    }

    fn delete_legacy(keychain: &Owned, account: &str) -> Result<(), Problem> {
        match find_legacy(keychain, account, None)? {
            // SAFETY: `item` 是剛找到的項目。
            Some(item) => check(unsafe { SecKeychainItemDelete(item.0) }),
            None => Ok(()),
        }
    }

    /// 執行 `security`，回傳結束碼與輸出。`input` 從標準輸入給，祕密不會出現在程序清單。
    fn tool(arguments: &[&str], input: &str) -> Result<(i32, Zeroizing<Vec<u8>>), Problem> {
        let failed = |_: std::io::Error| Problem::NeedsPerson;
        let mut child = Command::new(TOOL)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failed)?;
        // 寫完就關閉，工具才知道指令結束了。
        let sent = (child.stdin.take()).map_or(Ok(()), |mut pipe| pipe.write_all(input.as_bytes()));
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < TOOL_LIMIT => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Problem::NeedsPerson);
                }
            }
        };
        sent.map_err(failed)?;
        // 內容只有幾百個位元組，不會塞滿管線。
        let mut output = Zeroizing::new(Vec::with_capacity(4096));
        if let Some(mut pipe) = child.stdout.take() {
            pipe.read_to_end(&mut output).map_err(failed)?;
        }
        Ok((status.code().unwrap_or(-1), output))
    }

    /// 開發與測試時指定的鑰匙圈檔案。
    fn chosen() -> Result<Option<String>, Problem> {
        let Some(path) = std::env::var_os(OVERRIDE) else {
            return Ok(None);
        };
        let path = path.into_string().map_err(|_| Problem::NeedsPerson)?;
        let plain = !path.contains(['"', '\\', '\n']);
        plain.then_some(Some(path)).ok_or(Problem::NeedsPerson)
    }

    /// 呼叫前要先確認已經解鎖，否則工具會自己跳出系統視窗。
    fn read_item(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Problem> {
        let chosen = chosen()?;
        let mut arguments = vec!["find-generic-password", "-a", account, "-s", SERVICE, "-w"];
        arguments.extend(chosen.as_deref());
        match tool(&arguments, "")? {
            (0, text) => {
                let content = STANDARD.decode(text.trim_ascii());
                let content = content.map_err(|_| Problem::Damaged)?;
                Ok(Some(Zeroizing::new(content)))
            }
            (TOOL_NOT_FOUND, _) => Ok(None),
            _ => Err(Problem::NeedsPerson),
        }
    }

    pub fn read(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Problem> {
        let keychain = keychain()?;
        if let Some(content) = read_item(account)? {
            return Ok(Some(content));
        }
        let mut content = None;
        find_legacy(&keychain, account, Some(&mut content))?;
        if let Some(content) = &content {
            // 搬過去之後看板才讀得到。失敗時這次仍然可以用，下次再搬。
            let _ = write(account, content);
        }
        Ok(content)
    }

    pub fn delete(account: &str) -> Result<(), Problem> {
        let keychain = keychain()?;
        let chosen = chosen()?;
        let mut arguments = vec!["delete-generic-password", "-a", account, "-s", SERVICE];
        arguments.extend(chosen.as_deref());
        match tool(&arguments, "")?.0 {
            0 | TOOL_NOT_FOUND => delete_legacy(&keychain, account),
            _ => Err(Problem::NeedsPerson),
        }
    }

    pub fn write(account: &str, content: &[u8]) -> Result<(), Problem> {
        let keychain = keychain()?;
        let text = Zeroizing::new(STANDARD.encode(content));
        let place = chosen()?.map_or(String::new(), |path| format!(" \"{path}\""));
        // `-U` 會直接換掉原本的內容，不必先刪除。
        let command = Zeroizing::new(format!(
            "add-generic-password -U -a {account} -s \"{SERVICE}\" -w \"{}\"{place}\n",
            *text
        ));
        tool(&["-i"], &command)?;
        // 互動模式的結束碼不可靠，讀回來確認才算存好。
        match read_item(account)? {
            Some(saved) if *saved == content => {}
            _ => return Err(Problem::NeedsPerson),
        }
        // 舊的那一份已經沒有用；刪不掉也不影響。
        let _ = delete_legacy(&keychain, account);
        Ok(())
    }

    pub fn never_ask() {
        // SAFETY: 只設定這個程式要不要跳出視窗。
        unsafe { SecKeychainSetUserInteractionAllowed(0) };
    }
}
