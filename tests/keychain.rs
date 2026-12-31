//! 面板與看板的簽章不同，仍然要能讀到同一份金鑰。
//!
//! macOS 只對放在 `Library/Keychains` 底下的鑰匙圈檢查是哪個簽章建立的，所以測試用的檔案
//! 也要放在同名的資料夾；放在別處時，讀不到的問題不會出現。
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use token_usage_insights::sync::cloud::secrets::{self, Secrets};

const KEYCHAIN: &str = "TOKEN_USAGE_INSIGHTS_KEYCHAIN";
const JOB: &str = "KEYCHAIN_TEST_JOB";
const FOLDER: &str = "KEYCHAIN_TEST_FOLDER";

struct Setup {
    root: PathBuf,
    keychain: PathBuf,
}

impl Setup {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("tui-keychain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("Library/Keychains");
        std::fs::create_dir_all(&folder).unwrap();
        let keychain = folder.join("test.keychain-db");
        let setup = Self { root, keychain };
        for command in ["create-keychain", "unlock-keychain"] {
            setup.security(&[command, "-p", "test"]);
        }
        setup
    }

    fn security(&self, arguments: &[&str]) {
        let done = Command::new("/usr/bin/security")
            .args(arguments)
            .arg(&self.keychain)
            .status();
        assert!(done.unwrap().success(), "{arguments:?}");
    }

    /// 同一個程式的複本，換成另一個簽章。
    fn program(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        std::fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args(["-f", "-s", "-", "-i", &format!("test.{name}")])
            .arg(&path)
            .output();
        assert!(signed.unwrap().status.success());
        path
    }

    fn run(&self, program: &Path, job: &str) -> String {
        let output = Command::new(program)
            .args(["--exact", "helper", "--nocapture", "--test-threads=1"])
            .env(KEYCHAIN, &self.keychain)
            .env(JOB, job)
            .env(FOLDER, &self.root)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let line = text.lines().find_map(|line| line.split_once("結果："));
        line.unwrap_or_else(|| panic!("{text}")).1.to_string()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/security")
            .arg("delete-keychain")
            .arg(&self.keychain)
            .output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 由下面的測試以另一個程式執行；直接執行時什麼都不做。
#[test]
fn helper() {
    let Ok(job) = std::env::var(JOB) else {
        return;
    };
    assert!(std::env::var_os(KEYCHAIN).is_some());
    secrets::never_ask();
    let folder = PathBuf::from(std::env::var_os(FOLDER).unwrap());
    let result = match job.split_once(' ') {
        Some(("save", secret)) => {
            let secrets = Secrets {
                access_key_id: "AKEXAMPLE".into(),
                secret_access_key: secret.into(),
                sync_key: "TUI1-EXAMPLE".into(),
            };
            format!("{:?}", secrets::save(&folder, &secrets))
        }
        _ if job == "load" => {
            let secret = secrets::load(&folder);
            let secret = secret.map(|found| found.map(|found| found.secret_access_key.clone()));
            format!("{secret:?}")
        }
        _ => format!("{:?}", secrets::delete(&folder)),
    };
    println!("\n結果：{result}");
}

#[test]
fn programs_with_other_signatures_share_the_keys() {
    let setup = Setup::new();
    let (panel, dashboard) = (setup.program("panel"), setup.program("dashboard"));
    assert_eq!(setup.run(&dashboard, "load"), "Ok(None)");
    assert_eq!(setup.run(&panel, "save 祕密 \"一\""), "Ok(())");
    assert_eq!(setup.run(&dashboard, "load"), r#"Ok(Some("祕密 \"一\""))"#);
    // 看板更新後又是另一個簽章；面板換掉金鑰之後，讀到的要是新的。
    let updated = setup.program("dashboard-2");
    assert_eq!(setup.run(&panel, "save two"), "Ok(())");
    assert_eq!(setup.run(&updated, "load"), r#"Ok(Some("two"))"#);

    // 鎖住時馬上回報，不跳出系統視窗，也不會當成沒有設定。
    setup.security(&["lock-keychain"]);
    let started = std::time::Instant::now();
    for job in ["load", "save three", "delete"] {
        assert_eq!(setup.run(&dashboard, job), "Err(NeedsPerson)", "{job}");
    }
    assert!(started.elapsed().as_secs() < 10);
    setup.security(&["unlock-keychain", "-p", "test"]);
    assert_eq!(setup.run(&panel, "load"), r#"Ok(Some("two"))"#);
    assert_eq!(setup.run(&updated, "delete"), "Ok(())");
    assert_eq!(setup.run(&panel, "load"), "Ok(None)");
}
