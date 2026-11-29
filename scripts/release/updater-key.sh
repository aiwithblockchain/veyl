#!/usr/bin/env bash
#
# 用法：
#   source scripts/release/updater-key.sh
#   veyl_updater_key_load      # 从钥匙串读入签名环境变量
#   veyl_updater_key_clear     # 构建结束后清掉
#
#   bash scripts/release/updater-key.sh --check    # 只看是否存在，不读值
#
# 钥匙串条目（generic password，按服务名查找）：
#   veyl-tauri-updater            私钥文本（tauri signer generate 产出的私钥文件内容）
#   veyl-tauri-updater-password   私钥密码
#
# 首次写入（条目按登录用户 + 服务名定位，与 PM 给的读取方式一致）：
#   security add-generic-password -a "$USER" -s veyl-tauri-updater -w "$(cat ~/路径/veyl.key)"
#   security add-generic-password -a "$USER" -s veyl-tauri-updater-password -w '密码'
#
# 硬规则：
#   - 私钥与密码只进 TAURI_SIGNING_PRIVATE_KEY / TAURI_SIGNING_PRIVATE_KEY_PASSWORD，
#     永不打印、永不写文件、永不进日志。这里只报告长度。
#   - 已经设置 TAURI_SIGNING_PRIVATE_KEY 时直接沿用（CI 用 secret 注入），不碰钥匙串。

VEYL_UPDATER_KEY_ITEM="${VEYL_UPDATER_KEY_ITEM:-veyl-tauri-updater}"
VEYL_UPDATER_PASSWORD_ITEM="${VEYL_UPDATER_PASSWORD_ITEM:-veyl-tauri-updater-password}"
VEYL_KEYCHAIN_ACCOUNT="${VEYL_KEYCHAIN_ACCOUNT:-${USER:-}}"

_veyl_keychain_get() {
  command -v security >/dev/null 2>&1 || return 1
  # 条目是按「登录用户 + 服务名」存的：带 -a 精确匹配，避免同名条目让 security 交互选。
  if [ -n "$VEYL_KEYCHAIN_ACCOUNT" ]; then
    security find-generic-password -a "$VEYL_KEYCHAIN_ACCOUNT" -s "$1" -w 2>/dev/null
  else
    security find-generic-password -s "$1" -w 2>/dev/null
  fi
}

# 返回 0 表示私钥已就位（环境变量或钥匙串），不输出任何敏感内容。
veyl_updater_key_present() {
  [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] && return 0
  local key
  key="$(_veyl_keychain_get "$VEYL_UPDATER_KEY_ITEM")" || return 1
  [ -n "$key" ]
}

veyl_updater_key_load() {
  if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
    printf '  签名私钥：沿用已设置的 TAURI_SIGNING_PRIVATE_KEY（%s 字节）\n' \
      "${#TAURI_SIGNING_PRIVATE_KEY}"
    return 0
  fi

  if ! command -v security >/dev/null 2>&1; then
    printf '错误：当前系统没有 security 命令，无法从钥匙串读取签名私钥。\n' >&2
    printf '  请设置 TAURI_SIGNING_PRIVATE_KEY 与 TAURI_SIGNING_PRIVATE_KEY_PASSWORD 环境变量。\n' >&2
    return 1
  fi

  local key pass
  key="$(_veyl_keychain_get "$VEYL_UPDATER_KEY_ITEM")" || key=""
  if [ -z "$key" ]; then
    printf '错误：钥匙串里没有签名私钥（服务名 %s）。\n' "$VEYL_UPDATER_KEY_ITEM" >&2
    printf '  先写入：security add-generic-password -a "$USER" -s %s -w "<私钥文件内容>"\n' \
      "$VEYL_UPDATER_KEY_ITEM" >&2
    return 1
  fi

  pass="$(_veyl_keychain_get "$VEYL_UPDATER_PASSWORD_ITEM")" || pass=""
  export TAURI_SIGNING_PRIVATE_KEY="$key"
  export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$pass"
  if [ -n "$pass" ]; then
    printf '  签名私钥：已从钥匙串读取（私钥 %s 字节，密码已读取）\n' "${#key}"
  else
    printf '  签名私钥：已从钥匙串读取（私钥 %s 字节，密码为空）\n' "${#key}"
  fi
}

veyl_updater_key_clear() {
  unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD
}

veyl_updater_key_check() {
  local key_state="缺失" pass_state="缺失" key
  if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
    key_state="环境变量已设置（${#TAURI_SIGNING_PRIVATE_KEY} 字节）"
  else
    key="$(_veyl_keychain_get "$VEYL_UPDATER_KEY_ITEM")" || key=""
    [ -n "$key" ] && key_state="钥匙串已存在（${#key} 字节）"
  fi
  if [ -n "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" ]; then
    pass_state="环境变量已设置"
  elif _veyl_keychain_get "$VEYL_UPDATER_PASSWORD_ITEM" >/dev/null 2>&1; then
    pass_state="钥匙串已存在"
  fi
  printf '私钥（%s）：%s\n' "$VEYL_UPDATER_KEY_ITEM" "$key_state"
  printf '密码（%s）：%s\n' "$VEYL_UPDATER_PASSWORD_ITEM" "$pass_state"
  veyl_updater_key_present
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  case "${1:-}" in
    --check) veyl_updater_key_check ;;
    -h|--help)
      sed -n '2,24p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      ;;
    *)
      cat <<'EOF'
用法：
  source scripts/release/updater-key.sh    在脚本里调用 veyl_updater_key_load
  bash scripts/release/updater-key.sh --check
EOF
      ;;
  esac
fi
