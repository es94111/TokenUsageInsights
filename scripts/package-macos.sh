#!/bin/bash
# 把桌面程式包成可以雙擊開啟的 App：scripts/package-macos.sh [輸出資料夾]
#
# 預設用本機簽章，只能在這台電腦使用。要給別台電腦安裝，需要自己的
# Developer ID 憑證與公證設定：
#   SIGN_IDENTITY='Developer ID Application: …' NOTARY_PROFILE=token-panel scripts/package-macos.sh
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="${1:-$root/dist}"
identity="${SIGN_IDENTITY:--}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)"
app="$out/Token 戰情室.app"

# 和 GPUI Kit 支援的最舊系統相同。
export MACOSX_DEPLOYMENT_TARGET=15.0
# 執行檔裡不留下建置這台電腦的路徑。
crates="${CARGO_HOME:-$HOME/.cargo}/registry/src"
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=."$'\x1f'"--remap-path-prefix=$crates=crates"
(cd "$root/desktop" && cargo build --release --locked)

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
new="$work/Token 戰情室.app"
mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources" "$out"
cp "$root/desktop/target/release/token-panel" "$new/Contents/MacOS/token-panel"
# 設定教學的指令要用到收集腳本。
cp -R "$root/shell" "$new/Contents/Resources/shell"
cp -R "$root/desktop/assets/licenses" "$new/Contents/Resources/licenses"
host="$(rustc -vV | sed -n 's/^host: //p')"
(cd "$root" && node scripts/licenses.mjs "$host") > "$new/Contents/Resources/licenses/THIRD-PARTY.txt"

icons="$work/icon.iconset"
mkdir "$icons"
for side in 16 32 128 256; do
  sips -z $side $side "$root/static/favicon-v2.png" --out "$icons/icon_${side}x${side}.png" >/dev/null
done
sips -z 32 32 "$root/static/favicon-v2.png" --out "$icons/icon_16x16@2x.png" >/dev/null
sips -z 256 256 "$root/static/favicon-v2.png" --out "$icons/icon_128x128@2x.png" >/dev/null
iconutil -c icns "$icons" -o "$new/Contents/Resources/app.icns"

cat > "$new/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Token 戰情室</string>
  <key>CFBundleDisplayName</key><string>Token 戰情室</string>
  <key>CFBundleIdentifier</key><string>com.tokenusageinsights.app</string>
  <key>CFBundleExecutable</key><string>token-panel</string>
  <key>CFBundleIconFile</key><string>app</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleDevelopmentRegion</key><string>zh-Hant</string>
  <key>CFBundleLocalizations</key>
  <array><string>zh-Hant</string><string>zh-Hans</string><string>en</string><string>ja</string><string>ko</string></array>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>com.tokenusageinsights.app</string>
    <key>CFBundleURLSchemes</key><array><string>token-usage-insights</string></array>
  </dict></array>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$new/Contents/Info.plist" >/dev/null

if [[ "$identity" == - ]]; then
  codesign --force --options runtime --sign - "$new"
else
  codesign --force --options runtime --timestamp --sign "$identity" "$new"
fi
codesign --verify --strict "$new"

if [[ -n "${NOTARY_PROFILE:-}" ]]; then
  [[ "$identity" != - ]] || { echo "公證需要 SIGN_IDENTITY" >&2; exit 1; }
  ditto -c -k --keepParent "$new" "$work/submit.zip"
  xcrun notarytool submit "$work/submit.zip" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$new"
fi

# 全部成功才換掉舊的；舊的移到垃圾桶。
if [[ -e "$app" ]]; then
  mv "$app" "$HOME/.Trash/Token 戰情室 $(date +%Y%m%d-%H%M%S).app"
fi
mv "$new" "$app"
echo "已建立 ${app}，版本 ${version}"

# 公證過的才能給別台電腦，另外做成可以放進 GitHub Release 的 zip 與校驗碼。
if [[ -n "${NOTARY_PROFILE:-}" ]]; then
  zip="Token-Panel-v${version}-macos-$(uname -m).zip"
  # 不帶 macOS 的附屬資訊，否則用 unzip 解開會多出 `._` 檔案，簽章就會失效。
  ditto -c -k --norsrc --noextattr --noacl --keepParent "$app" "$out/$zip"
  (cd "$out" && shasum -a 256 "$zip" > "$zip.sha256")
  echo "已建立 ${out}/${zip}"
fi
