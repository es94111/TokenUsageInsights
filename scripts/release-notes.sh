#!/usr/bin/env bash
# 從 CHANGELOG.md 產生 GitHub Release 說明，輸出到 stdout。
# 用法：scripts/release-notes.sh 1.12.0
#
# CHANGELOG.md 必須有這個版本的「## [版本] - 日期」段落與文末的比較連結，
# 缺少任何一項都會失敗，避免發布沒有實際變更內容的 Release。
set -euo pipefail

version="${1:?請提供版本號，例如 1.12.0}"
tag="v${version}"
changelog="$(tr -d '\r' < "$(dirname "$0")/../CHANGELOG.md")"

section="$(awk -v heading="## [${version}] - " '
  index($0, "## [") == 1 { found = index($0, heading) == 1; next }
  /^\[[^]]+\]: / { found = 0 }
  found
' <<< "$changelog")"
if [[ -z "${section//[[:space:]]/}" ]]; then
  echo "CHANGELOG.md 沒有「## [${version}] - 日期」段落，或段落是空的。" >&2
  exit 1
fi

compare_url="$(awk -v label="[${version}]: " 'index($0, label) == 1 { print substr($0, length(label) + 1); exit }' <<< "$changelog")"
if [[ -z "$compare_url" ]]; then
  echo "CHANGELOG.md 文末沒有 [${version}] 的比較連結。" >&2
  exit 1
fi

cat <<NOTES
## Token 戰情室 ${tag}
${section}

### 安裝或更新

Linux 或 macOS：

\`\`\`bash
curl -fsSL https://raw.githubusercontent.com/es94111/TokenUsageInsights/main/scripts/get.sh | bash
\`\`\`

Windows PowerShell：

\`\`\`powershell
irm https://raw.githubusercontent.com/es94111/TokenUsageInsights/main/scripts/get.ps1 | iex
\`\`\`

已經安裝過的電腦可執行 \`token-usage-insights update\`。請不要使用 \`npx token-usage-insights\`，那會安裝沒有同步功能的上游版本。

手動下載時，請用 \`SHA256SUMS\` 驗證檔案。

### 完整差異

${compare_url}
NOTES
