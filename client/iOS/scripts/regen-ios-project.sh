#!/usr/bin/env bash
# 重新生成 iOS Xcode 工程（gen/apple）。project.yml 与 ios/ 下的 plist 是唯一源，
# 改完必须跑本脚本，否则 .xcodeproj 还是旧的。
#
#   bash scripts/regen-ios-project.sh
#
# 团队：优先 APPLE_DEVELOPMENT_TEAM，否则读 tauri.conf.json 的 bundle.iOS.developmentTeam。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

TEAM="${APPLE_DEVELOPMENT_TEAM:-$(python3 -I -c 'import json;print(json.load(open("src-tauri/tauri.conf.json"))["bundle"]["iOS"]["developmentTeam"])')}"

APPLE_DEVELOPMENT_TEAM="$TEAM" npm run tauri ios init -- --ci

# Tauri 在 gen 被清空时会生成带 macOS target 的 Podfile，这里收敛成最小 iOS 版本。
PODFILE="src-tauri/gen/apple/Podfile"
if [ -f "$PODFILE" ] && grep -q "veyl-ios_macOS" "$PODFILE"; then
  cat > "$PODFILE" <<'EOF'
# 当前不使用 CocoaPods；保留最小 Podfile 供 Tauri 流程识别。
target 'veyl-ios_iOS' do
  platform :ios, '16.0'
end
EOF
  echo "==> 已移除 Podfile 中不存在的 macOS target"
fi

echo "==> 工程已生成。提交前可做漂移检查："
echo "    git diff --exit-code src-tauri/gen/apple/project.pbxproj src-tauri/gen/apple/project.yml"
