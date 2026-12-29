//! 存取金鑰與同步金鑰，放在 macOS 的登入鑰匙圈，所有祕密合成一個項目。
//!
//! 面板寫入，看板在背景讀取。看板是臨時簽章，每次更新後鑰匙圈都會把它當成新的程式，所以
//! 建立時允許同一位使用者的其他程式讀取，否則每次更新都會跳出詢問，背景同步也會停住。
//! 內容在磁碟與備份裡仍然是加密的，登入後才能讀。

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
    use std::ffi::{c_char, c_void, CString};
    use std::ptr::{null, null_mut};

    const SERVICE: &str = "token-usage-insights sync";
    /// 開發與測試時改用另一個鑰匙圈檔案，不碰登入鑰匙圈。
    const OVERRIDE: &str = "TOKEN_USAGE_INSIGHTS_KEYCHAIN";
    const NOT_FOUND: i32 = -25300;
    const UNLOCKED: u32 = 1;
    const UTF8: u32 = 0x0800_0100;
    const GENERIC_PASSWORD: u32 = u32::from_be_bytes(*b"genp");

    type Ref = *const c_void;

    #[repr(C)]
    struct Attribute {
        tag: u32,
        length: u32,
        data: *const c_void,
    }

    #[repr(C)]
    struct Attributes {
        count: u32,
        list: *const Attribute,
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecACLAuthorizationDecrypt: Ref;
        fn SecKeychainOpen(path: *const c_char, keychain: *mut Ref) -> i32;
        fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> i32;
        fn SecKeychainGetStatus(keychain: Ref, status: *mut u32) -> i32;
        fn SecKeychainUnlock(
            keychain: Ref,
            length: u32,
            password: *const c_void,
            use_password: u8,
        ) -> i32;
        fn SecKeychainItemModifyAttributesAndData(
            item: Ref,
            attributes: *const Attributes,
            length: u32,
            data: *const c_void,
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
        fn SecAccessCreate(name: Ref, trusted: Ref, access: *mut Ref) -> i32;
        fn SecAccessCopyMatchingACLList(access: Ref, authorization: Ref) -> Ref;
        fn SecACLSetContents(acl: Ref, applications: Ref, name: Ref, prompt: u16) -> i32;
        fn SecKeychainItemCreateFromContent(
            class: u32,
            attributes: *const Attributes,
            length: u32,
            data: *const c_void,
            keychain: Ref,
            access: Ref,
            item: *mut Ref,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(value: Ref);
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFStringCreateWithBytes(
            allocator: Ref,
            bytes: *const u8,
            length: isize,
            encoding: u32,
            external: u8,
        ) -> Ref;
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

    fn find(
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
                SERVICE.len() as u32,
                SERVICE.as_ptr().cast(),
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

    pub fn read(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Problem> {
        let mut content = None;
        find(&keychain()?, account, Some(&mut content))?;
        Ok(content)
    }

    pub fn delete(account: &str) -> Result<(), Problem> {
        match find(&keychain()?, account, None)? {
            // SAFETY: `item` 是剛找到的項目。
            Some(item) => check(unsafe { SecKeychainItemDelete(item.0) }),
            None => Ok(()),
        }
    }

    pub fn write(account: &str, content: &[u8]) -> Result<(), Problem> {
        let keychain = keychain()?;
        let (length, data) = (content.len() as u32, content.as_ptr().cast());
        if let Some(item) = find(&keychain, account, None)? {
            // SAFETY: `item` 是剛找到的項目，只換掉內容。
            let status =
                unsafe { SecKeychainItemModifyAttributesAndData(item.0, null(), length, data) };
            return check(status);
        }
        // SAFETY: 屬性指到的字串在呼叫期間都還在；取得的物件都由 `Owned` 釋放。
        unsafe {
            let name = Owned(CFStringCreateWithBytes(
                null(),
                SERVICE.as_ptr(),
                SERVICE.len() as isize,
                UTF8,
                0,
            ));
            let mut access = null();
            check(SecAccessCreate(name.0, null(), &mut access))?;
            let access = Owned(access);
            let lists = Owned(SecAccessCopyMatchingACLList(
                access.0,
                kSecACLAuthorizationDecrypt,
            ));
            if lists.0.is_null() {
                return Err(Problem::NeedsPerson);
            }
            for index in 0..CFArrayGetCount(lists.0) {
                // 沒有指定程式，代表同一位使用者的任何程式都可以讀。
                let list = CFArrayGetValueAtIndex(lists.0, index);
                check(SecACLSetContents(list, null(), name.0, 0))?;
            }
            let attribute = |tag: &[u8; 4], text: &str| Attribute {
                tag: u32::from_be_bytes(*tag),
                length: text.len() as u32,
                data: text.as_ptr().cast(),
            };
            let list = [
                attribute(b"svce", SERVICE),
                attribute(b"acct", account),
                attribute(b"labl", SERVICE),
            ];
            let attributes = Attributes {
                count: list.len() as u32,
                list: list.as_ptr(),
            };
            let mut item = null();
            check(SecKeychainItemCreateFromContent(
                GENERIC_PASSWORD,
                &attributes,
                length,
                data,
                keychain.0,
                access.0,
                &mut item,
            ))?;
            drop(Owned(item));
        }
        Ok(())
    }

    pub fn never_ask() {
        // SAFETY: 只設定這個程式要不要跳出視窗。
        unsafe { SecKeychainSetUserInteractionAllowed(0) };
    }
}
