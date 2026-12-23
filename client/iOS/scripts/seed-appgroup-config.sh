#!/usr/bin/env bash
# 把一份 sing-box 配置写进模拟器的 App Group 容器，供扩展调试启动链路。
#
#   bash scripts/seed-appgroup-config.sh --udid booted --profile /path/to/config.json --id dev-1
#
# 真机上 App Group 只能由主 App 写入，本脚本不支持（会直接报错）。
# 配置与节点凭据不进入仓库，必须由参数传入。
set -euo pipefail

UDID=""
PROFILE=""
PROFILE_ID=""

while [ $# -gt 0 ]; do
  case "$1" in
    --udid) UDID="$2"; shift 2 ;;
    --profile) PROFILE="$2"; shift 2 ;;
    --id) PROFILE_ID="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ -z "$UDID" ] || [ -z "$PROFILE" ] || [ -z "$PROFILE_ID" ]; then
  echo "usage: $0 --udid <sim-udid|booted> --profile <config.json> --id <profileId>" >&2
  exit 2
fi
if [ ! -f "$PROFILE" ]; then
  echo "profile not found: $PROFILE" >&2
  exit 2
fi

if [ "$UDID" != "booted" ]; then
  DEVICE_DIR="$HOME/Library/Developer/CoreSimulator/Devices/$UDID"
else
  DEVICE_DIR="$HOME/Library/Developer/CoreSimulator/Devices/$(xcrun simctl list devices booted -j \
    | python3 -I -c 'import json,sys; d=json.load(sys.stdin)["devices"]; print(next(x["udid"] for v in d.values() for x in v if x["state"]=="Booted"))')"
fi
if [ ! -d "$DEVICE_DIR" ]; then
  echo "simulator device not found: $UDID" >&2
  exit 2
fi

GROUP_DIR=""
for candidate in "$DEVICE_DIR"/data/Containers/Shared/AppGroup/*; do
  meta="$candidate/.com.apple.mobile_container_manager.metadata.plist"
  [ -f "$meta" ] || continue
  identifier="$(plutil -extract MCMMetadataIdentifier raw -o - "$meta" 2>/dev/null || true)"
  if [ "$identifier" = "group.org.dessage.veyl.ios" ]; then
    GROUP_DIR="$candidate"
    break
  fi
done

if [ -z "$GROUP_DIR" ]; then
  echo "App Group container not found for this simulator." >&2
  echo "Install and launch the app once on the simulator so the group container is created." >&2
  exit 3
fi

mkdir -p "$GROUP_DIR/Library/veyl"
python3 -I - "$PROFILE" "$PROFILE_ID" "$GROUP_DIR/Library/veyl/config.json" <<'PY'
import json, sys
from datetime import datetime, timezone

profile_path, profile_id, out_path = sys.argv[1], sys.argv[2], sys.argv[3]
with open(profile_path) as f:
    config = json.load(f)
envelope = {
    "schemaVersion": 1,
    "profileId": profile_id,
    "writtenAt": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
    "config": config,
}
with open(out_path, "w") as f:
    json.dump(envelope, f, ensure_ascii=False, indent=2)
print(out_path)
PY

echo "==> wrote $GROUP_DIR/Library/veyl/config.json"
