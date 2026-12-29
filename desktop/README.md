# 原生面板

Token 戰情室的桌面程式，用 [GPUI Kit](https://github.com/longbridge/gpui-kit) 製作。外觀照原作者的網頁製作。目前完成外框、日報、月報、年報、區間報表、對話內容、全域搜尋、費用標準、匯入匯出、立即同步、設定教學與 S3 同步設定。還不能取代看板：背景收集與自動更新仍由看板負責。macOS 版放在 GitHub Release。

- 直接呼叫後端函式庫，不開任何連接埠。
- 報表用唯讀連線讀資料庫，可以和看板同時執行。只有匯入、撤銷匯入與「立即同步」會寫入。
- 「立即同步」在看板開著時請看板收集，沒開時才自己收集。`collect.lock` 確保同一時間只有一個程式在收集。
- 主題、語言、選取的 Agent、報表與圖表的選項存在資料庫旁的 `panel.json`。
- 看板收到新的用量時，畫面會在幾秒內自動更新；正在選東西時會等選完。
- 開啟多台電腦自動同步後，側欄會顯示最近一次的時間；失敗時用紅字寫出原因。
- 「多台電腦同步（S3）」把位置與選項寫進 `sync.json`，祕密只放在鑰匙圈；`sync.lock` 確保看板與面板不會同時同步。開發時用 `TOKEN_USAGE_INSIGHTS_KEYCHAIN=<測試鑰匙圈檔案>`，不要碰登入鑰匙圈。
- 報表、對話與對話框的文字都可以拖曳選取，用 ⌘C 複製；表格的各欄以 Tab 隔開，可以直接貼到試算表。
- 日報以 UTC 切日，時間用這台電腦的時區顯示，和看板相同。

## 執行

第一次會自動下載 `rust-toolchain.toml` 指定的 Rust 版本。

```bash
cd desktop
cargo run --release
```

用另一個資料夾的資料庫測試：`INSIGHTS_DIR=<資料夾> cargo run --release`

## 包成 App

```bash
scripts/package-macos.sh
```

會在 `dist/` 建立可以雙擊開啟的「Token 戰情室.app」，並讓 `token-usage-insights://` 網址用它開啟。預設是本機簽章，只能在建立它的電腦使用。給別台 Mac 安裝時，要用自己的 Developer ID 憑證簽章與公證，做法寫在腳本開頭。Windows 與 Linux 還沒有安裝檔。

## 用網址開啟報表

格式和網頁相同，兩邊複製的網址可以互相開啟：

```bash
cargo run --release -- 'http://localhost:3003/?agent=claude&tab=daily&date=2026-12-23&dir=~/work&chart=trend'
```

也可以在「更多」選單複製目前報表的網址（⌘⇧C），或開啟剪貼簿裡的網址（⌘⇧O）。只接受這台電腦的看板網址，不會連線。包成 App 後，`token-usage-insights://` 開頭的網址也能直接開啟。

## 測試

```bash
cargo test
# 不開視窗，把畫面存成圖片
DB=<資料庫> SHOTS=<輸出資料夾> cargo test --release --test shots
# 只拍名稱符合的畫面
ONLY=page-dark,menu DB=<資料庫> SHOTS=<輸出資料夾> cargo test --release --test shots
# 自己指定操作步驟
SCENE="demo light 1440x900 click:140,455 press:left" DB=<資料庫> SHOTS=<輸出資料夾> cargo test --release --test shots
```

## 規則

- 顏色與尺寸以原版網頁實際量到的值為準，不是 `DESIGN.md`，兩者不同。
- 表格與圖表的版面規則在 `panel/table.rs` 和 `chart/frame.rs`，測試用原版量到的數值核對。
- 對話與 Markdown 由 `text/` 自己排版，結果要和 Chrome 相同；改了規則就執行 `cargo test --test text`，它會和 `tests/chat.json` 裡 Chrome 實際排出來的位置核對。
- 對話裡的圖片只顯示名稱，不會下載；只有 http(s) 連結可以開啟；看不見或會改變方向的字元會顯示成 `⟨U+202E⟩`。
- K 線、會話階層與費用文字的規則在 `calc/`，要和 `static/chart-utils.js`、`static/session-utils.js` 一起改。
- 文字的行高由用到的字型決定（`i18n::edges`），每種語言不同，和 Chrome 相同。
- 會話表格只畫看得到的列。一天可能有數百個會話，全部畫出來會很慢。
- 記錄檔裡的文字都不可信。顯示前要去掉控制字元並限制長度。
- 所有文字放在 `locales/*.json`。五種語言缺一個，或 `{佔位符}` 不同，就無法建置。
- 數字的寫法以 `calc/format.rs` 為準，和看板相同。
- `gpui-kit` 的版本鎖死。升級時要重跑全部測試並重新檢查畫面。

## 字型與標誌

`assets/` 內附 IBM Plex Sans 與 IBM Plex Mono（SIL OFL 1.1，檔案未修改；載入時只在記憶體裡停用附標定位，反引號才不會疊到字母上），授權文字在 `assets/licenses/`。各工具的標誌屬於各公司的商標，只用來標示資料來源。

## 已知問題

- `zbus` 5.19.0 有 [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724)。只有 Linux 會用到，要等 gpui 更新，推出 Linux 版之前必須解決。
