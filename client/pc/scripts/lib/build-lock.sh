# 构建互斥：dev.sh 与 release-dmg.sh 共用 target/，也会各自往 bundle 目录里组装 .app。
# 两个构建同时跑时，后一个会在组装那一步失败，而且失败得很没道理——`install` 报
# `rename: … No such file or directory`，因为目标目录正被另一个进程整个换掉。
#
# 锁是「目录 + PID 文件」：`mkdir` 是原子的，天生互斥；持有者进程不在了就自动接管，
# 所以 `kill -9` 不会留下一把永远打不开的锁。
#
# 判断「谁持锁」的每一步都按并发下也不能判错来写：
#   * 判活用 `ps -p`，不用 `kill -0`：后者对别的用户的进程返回 EPERM，和「进程不存在」
#     一样是非零，会把正在跑的构建误判成残留抢掉。
#   * 挪走残留锁用 `mv`，不用先 `rm -rf` 再 `mkdir`：rename 是原子的，同时接管的两个进程
#     只有一个能挪成功，另一个回到循环重判；而 `rm -rf` 会把对方刚建好的锁目录整个删掉，
#     两个进程于是都以为自己拿到了锁。挪完还要核对挪到的是不是那把残留锁：不是就放回去，
#     否则会把别人在判定之后新建的锁一起吞掉。
#   * 释放前核对 PID 文件里还是不是自己，免得删掉已经被别人接管的锁。
#   * PID 文件读不到（刚 mkdir 完还没写、或目录属于别的用户）时按「被占用」处理，不接管：
#     误判成残留的代价是两个构建互相踩，误判成占用的代价只是手动删一次锁。
#
# 用法：
#   source "$ROOT/scripts/lib/build-lock.sh"
#   acquire_build_lock "$ROOT/build/build.lock"
#   ……构建 / 签名 / 组装 / 安装……
#   release_build_lock
# acquire_build_lock 会顺手挂一个 EXIT 清理；调用方若另设了 EXIT trap（会顶掉它），
# 记得在自己那个 trap 里再调一次 release_build_lock——它是幂等的。

LOCK_HELD=0
BUILD_LOCK_DIR=""

# $1 是锁目录；读不到或没写过 PID 都返回空。
_lock_pid_in() {
  cat "$1/pid" 2>/dev/null || true
}

# $1 是 PID 文件里的内容；非数字一律当作「读不到」。
_lock_holder_alive() {
  case "${1:-}" in
    '' | *[!0-9]*) return 1 ;;
  esac
  ps -p "$1" -o pid= >/dev/null 2>&1
}

_lock_busy() {
  printf '错误：另一个构建正在跑（PID %s）。等它结束，或先停掉它。\n' "$1" >&2
  printf '      （确认那是残留的锁时，删掉 %s 即可）\n' "$BUILD_LOCK_DIR" >&2
  exit 1
}

release_build_lock() {
  [ "${LOCK_HELD:-0}" -eq 1 ] || return 0
  LOCK_HELD=0
  # 只删属于自己的锁：被接管过、或照提示手动重建过之后，这个目录已经换了主人。
  [ "$(_lock_pid_in "$BUILD_LOCK_DIR")" = "$$" ] || return 0
  rm -rf "$BUILD_LOCK_DIR" 2>/dev/null || true
}

acquire_build_lock() {
  if [ -z "${1:-}" ]; then
    printf '错误：acquire_build_lock 需要一个锁目录路径\n' >&2
    exit 1
  fi
  BUILD_LOCK_DIR="$1"
  LOCK_HELD=0
  # 调用方随后设的 EXIT trap 会顶掉这一个，所以它们各自也要还一次锁（见文件头）。
  trap 'release_build_lock' EXIT
  mkdir -p "$(dirname "$BUILD_LOCK_DIR")" 2>/dev/null || true

  local holder stale tries=0
  while :; do
    tries=$((tries + 1))
    if [ "$tries" -gt 10 ]; then
      printf '错误：反复抢构建锁失败。确认没有构建在跑之后，删掉 %s 再试。\n' "$BUILD_LOCK_DIR" >&2
      exit 1
    fi

    if mkdir "$BUILD_LOCK_DIR" 2>/dev/null; then
      if ! printf '%s\n' "$$" >"$BUILD_LOCK_DIR/pid" 2>/dev/null; then
        rm -rf "$BUILD_LOCK_DIR" 2>/dev/null || true
        printf '错误：写不了 %s/pid，构建锁没拿到。\n' "$BUILD_LOCK_DIR" >&2
        exit 1
      fi
      LOCK_HELD=1
      return 0
    fi

    holder="$(_lock_pid_in "$BUILD_LOCK_DIR")"
    _lock_holder_alive "$holder" && _lock_busy "$holder"
    if [ -z "$holder" ]; then
      # mkdir 成功、pid 还没写出来的那一瞬间也会落到这里：等一拍再看，
      # 免得把一个正在启动的构建的锁抢走。
      sleep 0.5
      holder="$(_lock_pid_in "$BUILD_LOCK_DIR")"
      _lock_holder_alive "$holder" && _lock_busy "$holder"
      if [ -z "$holder" ]; then
        printf '错误：%s 在，但读不到 PID，判断不了它是不是残留锁。\n' "$BUILD_LOCK_DIR" >&2
        printf '      确认没有构建在跑之后，删掉它再重试。\n' >&2
        exit 1
      fi
    fi

    # 残留锁：原子挪走。同时接管的两个进程里只有一个 mv 会成功。
    # mv 挪的是「这个路径此刻的东西」，所以挪完必须核对：判定为残留之后、mv 之前，
    # 这个路径可能已经被另一个进程换成了新锁——那就放回去，别把那把锁吞掉。
    stale="$BUILD_LOCK_DIR.stale.$$"
    if mv "$BUILD_LOCK_DIR" "$stale" 2>/dev/null; then
      if [ "$(_lock_pid_in "$stale")" = "$holder" ]; then
        rm -rf "$stale" 2>/dev/null || true
        printf '注意：接管了一个失效的构建锁（PID %s 已经不在了）\n' "$holder"
      elif [ ! -e "$BUILD_LOCK_DIR" ]; then
        mv "$stale" "$BUILD_LOCK_DIR" 2>/dev/null || rm -rf "$stale" 2>/dev/null || true
      else
        rm -rf "$stale" 2>/dev/null || true
      fi
    fi
  done
}
