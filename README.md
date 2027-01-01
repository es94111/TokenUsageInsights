# Token 戰情室 · TokenUsageInsights

在自己的電腦上查看 AI 程式開發工具用了多少 Token、費用集中在哪個模型或專案，並沿著會話時間軸回看提示詞、回覆與工具輸出。看板直接讀取本機日誌和 SQLite，無須提供 AI 供應商金鑰。費用是估算值，實際扣款以供應商帳單為準。

**[下載最新正式版](https://github.com/es94111/TokenUsageInsights/releases/latest)** · [多台電腦同步](#多台電腦同步sync) · [疑難排查](#疑難排查) · [開發與測試](#開發指令) · [私人安全通報](https://github.com/es94111/TokenUsageInsights/security/advisories/new) · [更新紀錄](https://github.com/es94111/TokenUsageInsights/blob/main/CHANGELOG.md)

> 這是 `es94111/TokenUsageInsights`，提供共用資料夾同步和 macOS 原生面板。`npx token-usage-insights` 取得的是上游套件，沒有本版的 `sync` 指令。其他語言的說明也可能沿用上游安裝方式。若從下載包閱讀，請到 [GitHub 專案](https://github.com/es94111/TokenUsageInsights) 查看完整文件。
>
> 繁體中文 · [简体中文](https://github.com/es94111/TokenUsageInsights/blob/main/README.zh-CN.md) · [English](https://github.com/es94111/TokenUsageInsights/blob/main/README.en.md) · [日本語](https://github.com/es94111/TokenUsageInsights/blob/main/README.ja.md) · [한국어](https://github.com/es94111/TokenUsageInsights/blob/main/README.ko.md)

## 最短上手路徑

第一次使用，先在自己的電腦上執行解壓後的看板。這條路徑不需要 Node.js、Rust 或背景服務。啟動會建立本機資料庫並掃描現有紀錄。用過舊版看板請先看[舊資料遷移](#舊資料遷移)。只想用假資料測試，請跳到[隔離驗收](#隔離驗收)。

### 1. 下載與核對

從 [GitHub Releases](https://github.com/es94111/TokenUsageInsights/releases/latest) 的 Assets 下載同一版的 `SHA256SUMS` 和一個檔名以 `token-usage-insights-` 開頭的壓縮檔。依檔名結尾選擇平台。

| 電腦 | 看板與 CLI 壓縮檔結尾 |
| --- | --- |
| macOS，Apple 晶片 | `aarch64-apple-darwin.tar.gz` |
| macOS，Intel | `x86_64-apple-darwin.tar.gz` |
| Linux 或 WSL，x86-64 | `x86_64-unknown-linux-gnu.tar.gz` |
| Windows 10／11，x64 | `x86_64-pc-windows-msvc.zip` |

在只放這次下載檔案的資料夾執行對應指令。比對輸出的 SHA-256 與 `SHA256SUMS` 內**同一檔名**的值。若不一致，停止安裝並重新確認來源。核對後解壓整個資料夾，保留執行檔旁的 `static/`、`shell/` 和 `scripts/`。

- macOS 用 `shasum -a 256 token-usage-insights-*.tar.gz`。
- Linux 或 WSL 用 `sha256sum token-usage-insights-*.tar.gz`。
- Windows PowerShell 用 `Get-FileHash -Algorithm SHA256 .\token-usage-insights-*.zip`。

### 2. 確認版本並啟動

**升級前先確認舊看板使用的資料目錄。** 在舊看板的 `/api/version` 查 `data_dir`。若已停機或舊版未提供此欄位，核對原啟動命令與服務的 `INSIGHTS_DIR`、[預設位置](#本地資料同步方式)和[舊資料位置](#舊資料遷移)。先記下原程序的工作目錄、服務環境變數和[生效的設定檔](#config-file)。`data_dir` 和來源環境變數若是相對路徑，請以**原程序的工作目錄**換算絕對路徑。關閉面板、停止舊看板與[背景服務](#管理服務)，備份實際使用的 `token_usage_insights.db` 與現有的 `-wal`、`-shm` 檔案。

若原本使用自訂設定，請沿用原工作目錄和服務環境，以新版執行檔的絕對路徑啟動，或在原服務中更新程式。啟動後再核對 `/api/version` 的 `data_dir` 和預期的絕對路徑是否指向同一處。從 [v1.15.2](https://github.com/es94111/TokenUsageInsights/blob/main/CHANGELOG.md#1152---2026-12-31) 之前的版本升級時，首次收集會清除重複的 Copilot 用量，總數可能下降。

首次使用或沿用預設值時，在解壓後含有執行檔的目錄開啟終端機。前兩行不會啟動服務或交換資料。版本應符合下載的標籤，`sync usage` 應列出 `auto`、`publish` 和 `pull`。

macOS、Linux 或 WSL

```bash
./token-usage-insights --version
./token-usage-insights sync --help
./token-usage-insights
```

Windows PowerShell

```powershell
.\token-usage-insights.exe --version
.\token-usage-insights.exe sync --help
.\token-usage-insights.exe
```

### 3. 查看第一筆用量

終端機印出 `Token 戰情室 v… is running on: http://localhost:3003` 後，互動式終端機通常會開啟瀏覽器。也可以手動開啟 [本機看板](http://localhost:3003)。若改過連接埠，請使用終端機顯示的網址。從上游切換過來時，開啟同一網址的 `/api/version`，比對 `version` 與剛才的 `--version`，確認現在提供服務的版本。

選擇曾在這台電腦使用的工具和有紀錄的日期，點一筆會話查看明細。看到空白報表時，先查[資料來源](#資料來源)和[看板沒有資料](#看板沒有資料)。沒有使用過的工具可以留空。完成後回終端機按 `Ctrl+C` 停止看板。

**預設只監聽 `127.0.0.1`，看板沒有登入機制。** 請勿把連接埠公開給其他電腦。程式更新和價格檔會分別連到 GitHub。要跨機使用，先了解[哪些資料可能離開電腦](https://github.com/es94111/TokenUsageInsights/blob/main/SECURITY.md#哪些資料可能離開電腦)。

如果 Codex 的對話分成多個檔案，報表會接續計算所選期間的用量輪號。一次提示可能產生多筆用量。若部分檔案遺失或無法解壓，[全域搜尋](https://github.com/es94111/TokenUsageInsights/blob/main/screenshots/codex-gap-search.png)仍會列出已索引的摘要。標示「無法跳轉」的訊息只能查看摘要，其他訊息可照常開啟。把完整檔案放回原處後，等下一次同步再搜尋。

## 支援功能

| 想做的事 | 操作 |
| --- | --- |
| 比較各工具的用量 | 選「全部 Agent」或單一工具，再切換日、月、年、自訂區間。檢查輸入、輸出、快取、推理、請求次數與費用。 |
| 找出費用來源 | 依模型、工作目錄或會話查看明細。找不到適用價格時會標示「未計價」，詳見[自訂模型價格](#自訂模型價格)。 |
| 還原一次工作 | 在原電腦打開會話時間軸。可見內容取決於原始日誌，可能包含子代理、推理文字、工具參數、結束碼與輸出。 |
| 在多台電腦看同一份統計 | 選[自動同步](#多台電腦同步sync)。只搬一次用量可用 [JSON 匯入與匯出](#匯入--匯出跨機器彙整)。 |
| 登入後自動收集 | 確定前景看板可用，再[安裝常駐服務](#常駐服務)。 |
| 回報問題或參與開發 | 先[診斷資料來源](#疑難排查)。安全問題走[私人通報](https://github.com/es94111/TokenUsageInsights/blob/main/SECURITY.md)，改程式請先看 [AGENTS.md](https://github.com/es94111/TokenUsageInsights/blob/main/AGENTS.md)。 |

### 原生桌面面板（macOS）

Apple 晶片、macOS 15 以上可從[發行清單](https://github.com/es94111/TokenUsageInsights/releases)找最近附有面板的版本，例如 [v1.15.2](https://github.com/es94111/TokenUsageInsights/releases/tag/v1.15.2)。面板另行簽章及公證，可能比看板晚發布。下載同一版的 `Token-Panel-<tag>-macos-arm64.zip` 和同名的 `.zip.sha256` 校驗檔，在只放這兩個檔案的目錄執行 `shasum -a 256 -c Token-Panel-*.zip.sha256`。確認檔名正確且結果為 `OK`，再解壓並將 App 移到「應用程式」。

面板和看板可同時開啟。面板不開連接埠，直接讀本機資料庫，支援報表、對話、搜尋、匯入匯出和 [S3 設定](#用-s3-同步macos-面板)。

背景收集、自動同步、價格與看板程式更新由看板負責。面板要另行下載新版。首次使用請先讓看板完成一次收集。詳見[原生面板說明](https://github.com/es94111/TokenUsageInsights/blob/main/desktop/README.md)。

## 資料來源

除了 Copilot CLI 的 Status Line 收集器，其餘工具可直接讀取已有的本機紀錄。下表的 `~` 代表使用者家目錄，Windows 對應 `%USERPROFILE%`。路徑不同時用[環境變數](#環境變數)指定主要來源，若有多份資料則用[額外來源](#additional-sources)。

| 工具 | 預設讀取位置 | 如何解讀 |
| --- | --- | --- |
| Google Antigravity CLI／App | `~/.gemini/antigravity-cli/`、`~/.gemini/antigravity/` | 兩者都保留 `brain/` 與 `conversations/`。CLI 和 App 分開標記，同 ID 仍可分辨。相容舊 `usage/`。 |
| [GitHub Copilot CLI](#github-copilot-cli-設定) | `~/.copilot/usage/usage-YYYY-MM-DD.jsonl` | 先完成 Status Line 設定，確認新紀錄寫入。 |
| GitHub Copilot App | `~/.copilot/data.db`、`~/.copilot/session-store.db` | App、CLI、VS Code 合併顯示，會話列標示來源。App 用量不足以取代 CLI 時會保留兩份供核對。 |
| GitHub Copilot Chat | VS Code Stable／Insiders 的 `User/workspaceStorage/` | 讀取 `chatSessions`。有對應 `GitHub.copilot-chat/debug-logs` 時可還原快取用量。缺少欄位時可能顯示 0。 |
| Codex Desktop／CLI | `~/.codex/sessions/`、`~/.codex/archived_sessions/` | 包含封存會話。額度來自最近一次本機紀錄，舊格式可能無法分辨來源。 |
| Claude Code | `~/.claude/projects/` | 依各專案的本機會話讀取。 |
| Cursor | `~/.cursor/projects/` | Token 由文字估算，另唯讀查詢 `state.vscdb`。無法唯一辨識模型時顯示 `Unknown Model`。 |
| Grok Build | `~/.grok/sessions/` | 讀 `updates.jsonl`。優先使用供應商回報，僅有上下文快照時標示 `Context`。 |
| Pi Coding Agent／OMP | `~/.pi/agent/sessions/`、`~/.omp/agent/sessions/` | 使用 `usage.cost`。回報 0 時改依當時價格估算，辨識 `/fork` 和 `/clone` 複製的紀錄。 |
| Muse Code | `~/.local/share/muse/sessions/` | 從各日期與會話下的 `session.jsonl` 還原用量與時間軸。 |
| MiniMax Code | `~/.minimax/v2/sessions/` | 合併 `messages.jsonl` 與 `snapshots/*.jsonl`，依 `message_id` 去重。唯讀查詢 `sqlite/runtime-state.sqlite` 補充標題與路徑。 |

VS Code 預設在 macOS 的 `~/Library/Application Support/`、Linux 的 `~/.config/` 或 Windows 的 `%APPDATA%` 下找 `Code` 與 `Code - Insiders`。使用自訂位置時，`VSCODE_USER_DATA_DIR` 指向含 `User/workspaceStorage` 的目錄，會與平台預設來源一起掃描。

### GitHub Copilot CLI 設定

在看板選 Copilot 並開啟設定教學。Windows 請採用教學產生的 PowerShell 命令，保留路徑與編碼方式，無須 Bash 或 `jq`。macOS 或 Linux 可依下列步驟手動設定。

先用 `command -v jq` 確認可找到 `jq`。在解壓目錄執行以下命令安裝收集器。若已有同名檔案，先比對內容，保留自訂腳本。

```bash
mkdir -p "$HOME/.copilot"
if [ ! -e "$HOME/.copilot/statusline-token.sh" ]; then
  install -m 755 shell/copilot/statusline-token.sh "$HOME/.copilot/statusline-token.sh"
fi
```

在 `~/.copilot/settings.json` 合併下方的 `statusLine` 物件，將範例路徑換成實際絕對路徑。保留其他設定。若已有狀態列命令，先確認如何共用。

```json
{
  "statusLine": {
    "type": "command",
    "command": "/ABSOLUTE/HOME/.copilot/statusline-token.sh",
    "padding": 1
  }
}
```

用 `jq empty ~/.copilot/settings.json` 檢查 JSON 語法。重新進入 Copilot CLI，下次使用後確認 `usage/` 產生當日紀錄，再回看板檢查來源。

## 本地資料同步方式

看板啟動時初始化 `token_usage_insights.db`，立即收集一次，再每 5 秒增量讀取本機日誌。按「立即同步」會重新讀取來源設定並掃描本機。網頁重新整理、本機收集和跨機同步各有獨立的執行間隔。

資料庫預設在 macOS／Linux 的 `~/.token-usage-insights/` 或 Windows 的 `%LOCALAPPDATA%\TokenUsageInsights\`。請放在本機磁碟。原始對話仍須從來源檔案讀取，請分開保存。

### 網址參數（深層連結）

可以把目前報表存成書籤。例如 `http://localhost:3003/?agent=codex&tab=monthly&date=2026-09`。分享前先移除私人路徑和裝置識別資料。接收者打開 `localhost` 時，看到的是自己電腦上的看板。

| 參數 | 用途 |
| --- | --- |
| `agent` | `all`、`antigravity`、`copilot`、`codex`、`claude`、`cursor`、`grok`、`pi`、`omp`、`muse`、`mcode`。 |
| `tab`、`date` | `daily` 用 `YYYY-MM-DD`，`monthly` 用 `YYYY-MM`，`yearly` 用 `YYYY`。 |
| `tab=range` | 搭配 `start` 和 `end`，格式均為 `YYYY-MM-DD`。 |
| `dir`、`chart` | 日報可用完整工作路徑、`~` 開頭的路徑或唯一尾碼篩選，路徑請用 URL 編碼。圖表可選 `kline` 或 `trend`。 |
| `device` | 篩選電腦。已設定跨機同步時，請從看板選取電腦後複製網址。單機查詢請省略此參數，以免無效的篩選條件讓日期跳回今天。 |

## 多台電腦同步（`sync`）

每台電腦都要有自己的看板、資料庫和 `device.json`。請先完成本機收集，確認看板已顯示用量。**不要共用 SQLite 或複製裝置 ID。** 自動同步需要看板持續執行，關閉網頁不會停止背景服務。

| 方式 | 適用情境 | 看板自動送出／讀取間隔 |
| --- | --- | --- |
| 共用資料夾 | 可在各台電腦存取同一個私人資料夾，包含跨作業系統使用 | 30 分鐘／5 分鐘 |
| [S3](#用-s3-同步macos-面板) | 多台 Mac 使用自己的 S3 相容儲存空間 | 60 分鐘／5 分鐘 |
| [匯出與匯入](#匯入--匯出跨機器彙整) | 一次性搬移或篩選特定日期、工具 | 手動操作 |

快照包含時間、工具、模型、Token、費用欄位與會話 ID。共用資料夾會傳送標題，S3 預設也會傳送。**標題可能含第一句提示詞的前 100 字。** 其餘對話、工作目錄、逐字稿路徑與手動匯入的用量不隨快照傳送。共用資料夾中的檔案可被有權限的人讀取，請先確認成員與[分享範圍](https://github.com/es94111/TokenUsageInsights/blob/main/SECURITY.md#哪些資料可能離開電腦)。

### 用共用資料夾同步

以下 CLI 範例沿用解壓目錄的 `./token-usage-insights`。Windows 請改成 `.\token-usage-insights.exe`。若已[安裝到固定位置](#安裝選項與手動安裝)，可換成該執行檔的完整路徑。

**在各台電腦開啟同步。** 先確認共用資料夾已存在、可讀寫且已下載到本機。將 `筆電` 換成各台不同的名稱，把範例路徑換成該機的實際路徑。

```bash
./token-usage-insights sync rename "筆電"
./token-usage-insights sync auto --dir "$HOME/Shared/TokenUsage"
./token-usage-insights sync auto
```

**驗證兩台電腦已交換用量。** 確認最後一行顯示的同步路徑。想立即驗證時，按順序執行下列命令。

| 位置 | 命令 | 成功訊號 |
| --- | --- | --- |
| 第一台 | `./token-usage-insights sync publish --dir "$HOME/Shared/TokenUsage"` | 已寫入共用資料夾。等檔案下載到第二台再繼續。 |
| 第二台 | `./token-usage-insights sync pull --dir "$HOME/Shared/TokenUsage"` | 已讀入第一台的用量。 |
| 第二台 | `./token-usage-insights sync devices` | 清單列出兩台電腦。在側欄選第一台，核對一筆已知日期與工具的 Token 總數。 |

`./token-usage-insights sync auto --off` 會清除共用資料夾的自動同步設定。若這台電腦已設定 S3，也會暫停 S3 同步。已讀入的用量會保留。

交換檔放在共用資料夾的 `token-usage-insights/v1/devices/` 下。未下載完成時會沿用上次資料。若程式因筆數大幅減少而拒絕發布，先查是否換錯資料目錄或尚未收集完畢。確認減少符合預期後，才考慮手動發布的 `--force` 選項。

相同會話的相同紀錄只算一次，優先歸到本機，否則歸到較早加入的電腦。若先前手動匯入過同一段對話，跨機合併報表優先採用同步的版本。明細在來源電腦查看。各台依自己的價格設定算費用，估算金額可能不同。

### 用 S3 同步（macOS 面板）

1. 每台 Mac 更新看板和面板。在面板「更多」選擇「多台電腦同步（S3）」。使用專用的 bucket 與存取憑證，所需權限為 `s3:ListBucket`、`s3:GetObject`、`s3:PutObject`、`s3:DeleteObject`。
2. 在第一台輸入端點、bucket、資料夾前綴和存取資料，選「產生新的同步金鑰」，存入密碼管理器。若不想上傳標題，請先取消勾選「同步對話標題」。確認選項後按「儲存並同步」。**切換到 S3 會清除共用資料夾設定。**
3. 在其他 Mac 設定相同位置和同一把同步金鑰。每台都要先核對標題選項，再儲存並同步。確認同步成功時間和電腦清單。若從 v1.15.0 升級後只有手動同步成功，按[升級說明](https://github.com/es94111/TokenUsageInsights/blob/main/CHANGELOG.md#1151---2026-12-31)重新確認鑰匙圈存取。

內容上傳前會加密。連線設定在 `sync.json`，存取憑證和同步金鑰在 macOS 登入鑰匙圈。要停用或切回共用資料夾，在面板中斷 S3 連線，再另行設定資料夾。

遺失同步金鑰時，可在仍有設定的 Mac 選「顯示同步金鑰」。若全部遺失，舊的 S3 內容無法還原。保留各台本機資料，在每台中斷連線，再由第一台使用新前綴與新同步金鑰重建。若懷疑金鑰外洩，先依[外洩處置](https://github.com/es94111/TokenUsageInsights/blob/main/SECURITY.md#資料外洩處置)處理。

## 匯入 / 匯出（跨機器彙整）

在看板切到單一工具，選擇日期後使用匯出或匯入功能。網頁匯入上限為 200 MB。CLI 使用看板已收錄的資料，也會初始化資料庫。執行前請完成本機收集、關閉面板並停止看板和背景服務。下列是三種獨立操作，請選需要的一行。請使用尚未存在的輸出檔名，將匯出檔安全移到目的端後再執行匯入。

```bash
./token-usage-insights export --agent codex --date 2026-09 --out codex-2026-09.json
./token-usage-insights export-all --out all-usage.json
./token-usage-insights import --file all-usage.json
```

- `export` 接受日、月或年。`export-all` 包含本機原生及匯入用量，沒有 `--out` 時輸出到終端機。跨機同步收到的遠端列另存。**JSON 只用來搬移用量**，完整備份還要保存資料庫、原始日誌、設定和匯入歷程。
- 完整檔的 `exports` 陣列依工具與日期分組。`import` 依 `assistant` 辨識工具，舊檔缺欄位或需要篩選時可加 `--agent`。重複紀錄依工具與 `import_source_id` 去重。若中途失敗，先前成功的批次會保留，修正後可重試並比對總數。
- `export-all --out` 也接受 Azure Blob HTTPS SAS 網址。容器網址會自動命名，指定 Blob 可能覆寫同名物件。上傳須有建立和寫入權限。**成功輸出的匯入命令可能帶有存取權限**，請勿貼到聊天、版本庫或 CI 日誌。
- `import --url` 與 `--file` 擇一。網址須指向可讀的 HTTPS 檔案，下載上限 200 MB，不跟隨重新導向。要隔離檢視其他人的用量，可用 [Docker 操作說明](https://github.com/es94111/TokenUsageInsights/blob/main/docker/README.md) 建立獨立資料磁碟區。

## 環境變數

路徑可用絕對路徑或 `~`、`$HOME`、`%USERPROFILE%`、`%LOCALAPPDATA%`、`%APPDATA%` 前綴。對正在執行的服務更改環境變數後，要讓服務以新環境重新啟動。

| 用途 | 變數與預設行為 |
| --- | --- |
| 看板 | `HOST` 預設 `127.0.0.1`，`PORT` 預設 `3003`。一般模式下，非本機位址會退回 `127.0.0.1`。`TOKEN_USAGE_INSIGHTS_SERVICE=1` 可避免自動開啟瀏覽器。 |
| 資料庫與設定 | `INSIGHTS_DIR` 指定[資料目錄](#本地資料同步方式)，缺少時會建立。它不會改變各工具的來源位置。 |
| 更新 | `TOKEN_USAGE_INSIGHTS_AUTO_UPDATE` 預設啟用，設 `0` 可停用程式自動更新。`TOKEN_USAGE_INSIGHTS_UPDATE_INTERVAL_HOURS` 預設 24，有效範圍 1 到 87600 小時。 |
| Antigravity／Copilot | `ANTIGRAVITY_DIR`、`ANTIGRAVITY_APP_DIR`、`COPILOT_DIR`、`COPILOT_APP_DIR`。未指定 App 路徑時 Copilot App 沿用 `COPILOT_DIR`。 |
| VS Code | `VSCODE_USER_DATA_DIR`、`VSCODE_PORTABLE_DATA_DIR`。Portable 位置指向 `data` 目錄。 |
| 工具根目錄 | `CODEX_DIR`、`CLAUDE_DIR`、`CURSOR_DIR`、`GROK_DIR`、`PI_DIR`、`OMP_DIR`、`MUSE_DIR`、`MCODE_DIR`。指定工具根目錄，例如 `CODEX_DIR` 下應有 `sessions/`。 |
| 模型及會話中繼資料 | `CURSOR_STATE_DB`、`MCODE_STATE_DB` 分別指定 `state.vscdb` 和 `runtime-state.sqlite` 檔案。 |

<a id="config-file"></a>

### 設定檔 (config.yaml)

程式依序查找 `INSIGHTS_DIR`、平台預設資料目錄、目前工作目錄下的 `config.yaml`，只採用第一份存在的檔案。建議放在資料目錄，避免因啟動位置改變而讀到不同設定。更新選項依命令列、環境變數、設定檔、預設值的順序決定。下列各段可合併在同一份 YAML。

```yaml
auto_update: true
update_check_interval: 1  # 單位為天
```

<a id="additional-sources"></a>

### 額外資料來源

`additional_sources` 在主要來源之外追加根目錄。以 Codex 為例，指定包含 `sessions/` 和 `archived_sessions/` 的上層目錄。相對路徑以設定檔所在位置為準，Windows 路徑可用 YAML 單引號包住。

```yaml
additional_sources:
  codex:
    - '~/work-codex'
  claude:
    - '~/archive/claude'
  vscode:
    - '~/archive/Code'
```

其他可用鍵為 `antigravity`、`antigravity_app`、`copilot`、`copilot_app`、`cursor`、`grok`、`pi`、`omp`、`muse`、`mcode`。Pi 和 OMP 的根目錄下應有 `agent/sessions/`。`copilot` 也會檢查同一位置的 App 資料，分開存放時再指定 `copilot_app`。

存檔後按「立即同步」，在看板核對新來源的用量。需要查來源路徑時，請停止寫入並[在副本診斷](#在副本診斷)。相同實體目錄會去重。暫時離線的目錄會略過，移除設定後已收錄的用量仍在，原始會話可能無法打開。若解析失敗，先查縮排與路徑，程式不會自動改讀下一份設定。

<a id="custom-model-pricing"></a>

### 自訂模型價格

工具回報有效的非零費用時優先採用。否則先查自訂價格，再按用量發生當時的官方價格估算。官方價格檔每天獨立檢查，連線失敗時沿用既有價格。沒有適用價格時顯示「未計價」，請勿當成免費。

```yaml
pricing:
  models:
    local-demo:
      input: 0.20
      cache_input: 0.02
      output: 0.80
    local-alias: local-demo
```

以上是示例單價，以每百萬 Token 的美元計。`input` 與 `output` 必填，可填 0。固定單價會套用到該模型的歷史估算，別名也可指向「費用標準」裡的完整官方名稱，以保留分期計價。重新整理報表確認生效。個別設定有誤時先查看警告。

## 安裝選項與手動安裝

若想保留固定啟動命令，先停止前景看板。在已核對的解壓目錄選一種方式執行。安裝程式會更新指定位置的程式和靜態資源，請使用專屬目錄。

| 平台 | 安裝 | 預設啟動命令 |
| --- | --- | --- |
| macOS、Linux、WSL | `./install.sh` | `"$HOME/.local/bin/token-usage-insights"` |
| Windows PowerShell | `.\install.ps1` | `& "$HOME\bin\token-usage-insights.cmd"` |

也可從原始碼根目錄執行 [get.sh](scripts/get.sh) 或 [get.ps1](scripts/get.ps1) 自動下載並安裝。先檢視腳本，若需要逐檔核對雜湊，請採用[手動下載](#1-下載與核對)。

- macOS／Linux 需要 Bash、`curl` 與 `tar`。執行 `bash scripts/get.sh`，可用 `TOKEN_USAGE_INSIGHTS_VERSION` 指定 Release 標籤，例如 `TOKEN_USAGE_INSIGHTS_VERSION=v1.15.4 bash scripts/get.sh`。預設為最新正式版。`TOKEN_USAGE_INSIGHTS_INSTALL_DIR` 和 `TOKEN_USAGE_INSIGHTS_BIN_DIR` 分別控制安裝目錄與命令位置。
- Windows 執行 `.\scripts\get.ps1`，可用 `-Version`、`-InstallDir`、`-BinDir` 和 `-Port` 指定版本、位置與連接埠。
- 已安裝版可在啟動命令後加 `update --check` 查詢，確認後用 `update` 更新。指定版本可用 `update --target-version v1.15.4`。請只對固定安裝版執行原地更新。從原始碼執行時重新建置即可。

## 常駐服務

要在登入後自動收集，在解壓目錄選用下表的服務安裝命令。安裝後會啟動背景服務，請勿再同時手動啟動同一個看板。開啟 `http://localhost:3003/api/version` 確認版本與資料目錄，再開啟看板。

| 平台 | 安裝並啟動 | 查詢狀態 |
| --- | --- | --- |
| Linux，已提供使用者層級 systemd | `./install.sh --service` | `systemctl --user status token-usage-insights.service` |
| macOS，launchd | `./install.sh --service` | `launchctl print "gui/$(id -u)/com.tokenusageinsights"` |
| Windows PowerShell | `.\install.ps1 -Service` | `Get-ScheduledTask -TaskName "TokenUsageInsights_$env:USERNAME"`。若安裝時改用[啟動捷徑](#管理服務)，請到 `shell:startup` 查捷徑的 `-InstallDir` 參數及起始位置，並核對 `/api/version`。 |

### 管理服務

- **Linux** 用 `journalctl --user -u token-usage-insights.service -n 50` 查紀錄。暫停用 `systemctl --user stop token-usage-insights.service`，重啟用 `systemctl --user restart token-usage-insights.service`。要一併停用登入啟動，用 `systemctl --user disable --now token-usage-insights.service`。
- **macOS** 記錄在 `~/Library/Logs/`。重啟用 `launchctl kickstart -k "gui/$(id -u)/com.tokenusageinsights"`。要在本次登入期間卸載服務，用 `launchctl bootout "gui/$(id -u)" "$HOME/Library/LaunchAgents/com.tokenusageinsights.plist"`。要停用下次登入啟動，在卸載後將這份 plist 移到私人備份目錄。需要時再執行服務安裝命令。
- **Windows 排程** 在工作排程器核對帳號與安裝路徑，結束對應工作。若不希望下次登入自動啟動，另選「停用」。舊排程可能叫 `TokenUsageInsights`。
- **Windows 啟動捷徑** 按 Win+R 輸入 `shell:startup`，查看 `token-usage-insights.lnk` 的內容。目標程式為 `powershell.exe`，請用 `-File`、`-InstallDir` 參數與起始位置核對安裝目錄，再將這份捷徑移出啟動資料夾。這只影響下次登入。要停止現有程序，先儲存其他工作再登出、登入，或在工作管理員的「詳細資料」依命令列核對安裝路徑，先結束對應的 `run-service.ps1` 執行程序，再結束該目錄下仍在執行的看板。

維護前先確認該看板程序已結束，原來的埠已停止回應。Windows 的記錄在安裝位置的 `logs\`。

## 舊資料遷移

先關閉面板、停止舊服務並備份以下存在的檔案和對應的 `-wal`、`-shm`。

- **舊版統一資料庫**。當目標目錄沒有 `token_usage_insights.db`，開啟資料庫的命令會嘗試將 `~/.gemini/antigravity-cli/token_usage_insights.db` 搬到新位置。Windows 會先查 `%USERPROFILE%\.token-usage-insights\token_usage_insights.db`。這個搬移只處理主檔。若停機後仍有 `-wal`，請暫停遷移，將主檔與配套檔案一起複製到私人目錄，用 SQLite 在副本上核對最新紀錄並建立一致的備份。確認備份可還原且已包含最新交易後，再以這份完整資料建立新庫。不要單獨搬走主檔或刪掉 [WAL](https://www.sqlite.org/wal.html)。即使指定空白的 `INSIGHTS_DIR` 仍可能觸發搬移，測試請用[隔離驗收](#隔離驗收)。
- **各工具的獨立資料庫**。新看板第一次掃描會嘗試匯入下列檔案，成功後將舊資料庫改名加上 `.bak`。

  - `~/.gemini/antigravity-cli/antigravity_cli_token_insights.db`
  - `~/.copilot/copilot_cli_token_insights.db`
  - `~/.codex/codex_cli_token_insights.db`

重新開啟看板，比對同一工具、日期和用量，確認明細可讀再停用舊服務的自動啟動。若不一致，先停止寫入並保留新舊資料庫和原始日誌，從備份副本核對差異。不要直接覆蓋現有資料。

## 疑難排查

### 看板沒有資料

1. 開啟 `http://localhost:3003/api/version`。`version` 應與執行檔一致，`data_dir` 應是預期的資料目錄。`initial_sync_completed` 變成 `true` 才代表第一次收集完成。一直是 `false` 時查看啟動紀錄，先排除設定檔和讀取權限問題。
2. 依 UTC 日期查詢，確認選擇正確的工具與電腦，清除工作目錄篩選。只有某個工具空白時，先對照[資料來源](#資料來源)。日誌沒有對應日期的用量時，重新整理也不會產生紀錄。
3. 先記下 `data_dir`，再關閉面板、停止看板和[背景服務](#管理服務)。用[下方的副本範例](#在副本診斷)執行 `sources` 查根目錄。`--verbose` 可顯示未設定的舊路徑，切勿公開原始輸出。

| 看到的結果 | 下一步 |
| --- | --- |
| `Exists=no` | 核對目錄拼法、磁碟掛載與下載狀態。 |
| `Configured=no` | 這批紀錄的舊路徑已不在設定內，可能仍計入統計。核對是否搬過資料。 |
| `Rows=0` 或 `Sessions=0` | 確認來源根目錄層級、日誌格式和權限。Copilot CLI 另查狀態列收集器。 |
| 有筆數但無法開啟明細 | 檢查原始日誌是否還在本機。從其他電腦同步來的紀錄要回來源電腦查看。 |

### 來源診斷與快取重置（`sources` / `reset`）

#### 在副本診斷

**關閉面板、停止看板與背景服務後，先備份資料庫及同名的 `-wal`、`-shm`（若有）。** `sources` 和 `reset` 會先初始化資料庫，可能重建索引。`--dry-run` 只回滾重置交易，初始化仍會寫入。

用原看板的工作目錄解析 `data_dir` 和來源環境變數中的相對路徑，在診斷用終端機將來源變數設定為對應的絕對路徑。依[設定檔搜尋順序](#config-file)找出看板實際使用的 `config.yaml`，最後一個搜尋位置是原看板的工作目錄。若 `additional_sources` 含相對路徑，先另存一份私人副本，按**原設定檔所在目錄**將副本中的相對路徑改為絕對路徑，避免搬到暫存目錄後指向其他來源。

在 macOS 或 Linux 的解壓目錄執行下列 Bash 範例。把 `src` 改為剛才核對的 `data_dir` 絕對路徑。若使用其他位置的設定檔或上述私人副本，將 `cfg` 改為該檔案的完整路徑。只有確認沒有設定檔時才將該行改成 `cfg=""`，讓副本使用空設定並避免載入其他位置的檔案。

```bash
(
  set -eu
  umask 077
  src="$HOME/.token-usage-insights"
  cfg="$src/config.yaml"
  db=token_usage_insights.db
  test -s "$src/$db" || { echo "找不到原資料庫或檔案為空" >&2; exit 1; }
  if [ -n "$cfg" ] && [ ! -f "$cfg" ]; then
    echo "找不到指定的設定檔，請核對 cfg" >&2
    exit 1
  fi
  copy="$(mktemp -d)"
  printf '診斷副本存放在 %s\n' "$copy"
  cp "$src/$db" "$copy/"
  for f in "$db-wal" "$db-shm"; do
    if [ -f "$src/$f" ]; then cp "$src/$f" "$copy/"; fi
  done
  if [ -n "$cfg" ]; then
    cp "$cfg" "$copy/config.yaml"
  else
    printf '{}\n' > "$copy/config.yaml"
  fi
  export INSIGHTS_DIR="$copy"
  ./token-usage-insights sources --agent codex --verbose
  ./token-usage-insights reset --agent codex --mode cache --dry-run
)
```

`INSIGHTS_DIR` 的設定只在括號內有效。要換工具或測試其他模式，請修改括號內最後兩行，再執行整段。Windows 請另開 PowerShell，將資料庫與相關檔案複製到新的私人資料夾。把實際設定檔或已調整路徑的副本存成該資料夾的 `config.yaml`（無設定時內容填 `{}`）。將 `$env:INSIGHTS_DIR` 設為該副本的完整路徑，核對資料庫檔案後再執行最後兩行（改用 `.\token-usage-insights.exe`）。完成後關閉該視窗。副本也含有私人資料，請妥善保管。

檢查舊路徑時，先在副本執行 `sources --agent antigravity --verbose`。在同一個副本環境，用 `reset --agent antigravity --mode rows --source-dir "<舊目錄絕對路徑>" --dry-run` 核對影響。若用量列和來源登錄都刪除 0 筆，請看最後的提示。未登錄且沒有痕跡時會警告並傳回結束碼 1，請再次核對路徑。已登錄但沒有符合的列時，預演仍可成功。

| 模式 | 實際執行時的影響 |
| --- | --- |
| `cache`，預設 | 清除逐字稿同步游標與 Codex 檔案判讀快取，保留用量列、匯入批次和 hook 游標。適合換路徑後重新讀取。 |
| `rows` | 刪除範圍內本機收集的用量，保留匯入資料。只有此模式可搭配 `--source-dir`。 |
| `all` | 連同指定範圍的匯入列與匯入批次一起刪除。原始日誌無法重建這些匯入批次。 |

先在副本確認預期結果。只有確定要改動目標資料庫、已核對 `INSIGHTS_DIR` 並具備可還原備份時，才移除 `--dry-run`。`rows` 和 `all` 還須明確加上 `--yes`。預設會重掃來源並重建搜尋索引。完成後再比對 `sources`、用量總數及明細。

### 更換資料來源資料夾路徑

- Claude Code、Codex、Cursor、VS Code Copilot 的明細若仍指向舊位置，先用 `cache` 檢查。
- Antigravity、Copilot App 與部分 Copilot 逐筆紀錄以來源路徑區分。新舊路徑並存可能重算，先在副本用 `sources --verbose` 找舊路徑，再按舊來源範圍預演 `rows`。
- Grok、Pi、OMP、Muse、MiniMax Code 換路徑後若持續回報唯一鍵衝突，確認新來源完整後再針對該工具預演 `rows`。

### 連不上 `localhost:3003`

先查終端機實際監聽的位址及是否已有常駐服務。埠號衝突時可用 `PORT=3010 ./token-usage-insights`，Windows PowerShell 先執行 `$env:PORT = '3010'` 再啟動執行檔，開啟 `http://localhost:3010`。測試環境若禁止綁定本機埠，請改在允許回送連線的環境驗證，保留本機綁定設定。

## 開發指令

從原始碼建置需要 Git、Rust stable、Cargo 與平台的 C/C++ 編譯工具。macOS 用 Xcode Command Line Tools，Windows 用 Rust MSVC 和 Visual Studio Build Tools 的 C++ 工作負載。網頁及包裝測試用 Node.js 24 與 npm。面板使用[獨立工具鏈](https://github.com/es94111/TokenUsageInsights/blob/main/desktop/rust-toolchain.toml)。

```bash
git clone https://github.com/es94111/TokenUsageInsights.git
cd TokenUsageInsights
cargo build --locked
./target/debug/token-usage-insights sync --help
```

Windows 的可執行檔為 `.\target\debug\token-usage-insights.exe`。需要最佳化版本時用 `cargo build --release --locked`，執行檔會在 `target/release/`。各類改動的測試與交付條件見 [AGENTS.md](https://github.com/es94111/TokenUsageInsights/blob/main/AGENTS.md)。

### 隔離驗收

在 macOS 或 Linux 的儲存庫根目錄，先完成上面的建置，再執行下列命令。這個例子建立一筆 **42 Token** 的假 Codex 紀錄，讓你在沒有真實對話的情況下驗證整條收集流程。請選一個未使用的本機埠，下例用 `39103`。

```bash
(
  set -eu
  exe="$PWD/target/debug/token-usage-insights"
  demo="$(mktemp -d)"
  cd "$demo"
  mkdir -p .codex/sessions
  cat > .codex/sessions/rollout-2026-09-11T10-00-00-demo.jsonl <<'JSONL'
{"timestamp":"2026-09-11T10:00:00Z","type":"session_meta","payload":{"id":"demo","originator":"codex_cli_rs","source":"cli","cwd":"/demo"}}
{"timestamp":"2026-09-11T10:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":42,"cached_input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0,"total_tokens":42}}}}
JSONL
  exec env -i PATH="$PATH" HOME="$demo" INSIGHTS_DIR="$demo/db" \
    TOKEN_USAGE_INSIGHTS_SERVICE=1 PORT=39103 "$exe" --no-auto-update
)
```

`env -i` 排除既有來源設定，暫存家目錄和工作目錄避開預設日誌、舊資料庫與 `config.yaml`。`TOKEN_USAGE_INSIGHTS_SERVICE=1` 讓瀏覽器保持關閉。`--no-auto-update` 只停用程式自動更新，價格檔仍會獨立檢查。

等終端機顯示完成增量同步，另開一個終端機執行。第一個回應的 `initial_sync_completed` 應為 `true`，第二個回應的 `summary.total_tokens` 應為 `42`。等過下一輪同步後重查，仍應為 `42`。

```bash
curl -fsS http://127.0.0.1:39103/api/version
curl -fsS http://127.0.0.1:39103/api/codex/usage/2026-09-11
```

也可以開啟[範例日報](http://localhost:39103/?agent=codex&tab=daily&date=2026-09-11)核對畫面，應看到 `/demo`、1 個會話與當日累積 42 Token。範例只有用量事件，開啟會話時沒有對話訊息。回到第一個終端機按 `Ctrl+C`，測試資料留在暫存目錄。Windows 的多來源隔離範例見 [tests/device_sync.rs](https://github.com/es94111/TokenUsageInsights/blob/main/tests/device_sync.rs)。

### CI 驗證

[CI and Release](https://github.com/es94111/TokenUsageInsights/blob/main/.github/workflows/release.yml) 對送往 `main` 的 PR 與主線推送檢查格式、Clippy、前端、版本與發行說明，並在四個平台建置、安裝及驗證價格 API 和 SQLite。只有 `docs/`、`tasks/`、`public/` 下的變更可略過此流程，根目錄 Markdown 仍會觸發。原生面板另行測試與包裝。

### 維護者發行

新版本合併進 `main` 且檢查通過後，工作流程會用該次驗證過的壓縮檔建立標籤、`SHA256SUMS` 與 GitHub Release。已發行的版本只做檢查。本專案不發布到 npm。完整步驟見[發版驗收](https://github.com/es94111/TokenUsageInsights/blob/main/AGENTS.md#僅在獲授權發版時)。

## 畫面展示

![Codex 每日用量看板](https://raw.githubusercontent.com/es94111/TokenUsageInsights/main/screenshots/codex-daily-2026-07-07-desktop-chrome.png)

[MIT 授權](LICENSE)
