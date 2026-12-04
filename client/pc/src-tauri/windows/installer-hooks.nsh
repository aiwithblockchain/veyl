; veyl-cli 的 NSIS 安装钩子（Tauri v2 `bundle.windows.nsis.installerHooks`）。
;
; 安装阶段（currentUser 装文件，不弹 UAC）在文件就位后调用
;   <安装根>\veyl-cli-service.exe --install
; 该二进制在非提权调用下会自己请求一次管理员授权（UAC）：把服务复制到
; %ProgramFiles%\veyl-cli、收紧 %ProgramData%\veyl-cli 的 ACL、钉住
; <安装根>\veyl-cli.exe 的 SHA-256、投放随包运行时与规则归档，再注册并启动
; LocalSystem 服务。
; 交互上直接走系统 UAC；授权取消或安装失败时用「重试/取消」循环，用户回来后
; 可原地重试，不必重跑安装器。取消授权时应用其它功能可用，「接管全部流量」不可用。
;
; 卸载阶段在删文件之前调用同一二进制的 --uninstall（服务自提权）：停服务、删
; 服务注册、收掉遗留 sing-box、移除 Wintun 适配器、清理仍指向本机回环的系统
; 代理，再删 %ProgramFiles%\veyl-cli 与 %ProgramData%\veyl-cli。
;
; 静默安装/卸载都跳过服务步骤：无界面时弹 UAC 会卡住自动化（主客户端同款已知
; 限制）。升级时安装器先静默跑旧卸载器（服务保留），新版安装钩子在交互式安装
; 里重装服务并重新钉住客户端哈希。
;
; 已知限制：卸载时机器的代理租约（%USERPROFILE%\.veyl-cli\proxy-lease.json）
; 不在这里还原——先结束代理看门狗，再让 `--uninstall` 关掉指向死端口的代理；
; 用户自配的代理若在连接期间被覆盖，需要重新设置。开发脚本
; scripts\windows\dev-uninstall-service.ps1 的「有租约就拒绝继续」更严格，
; 是因为它直接删家目录；正式卸载器没有删家目录那一步。
;
; 所有系统命令都用绝对路径（$SYSDIR\...），不依赖 PATH。

!define VEYLCLI_LOG_HINT "日志：%ProgramData%\veyl-cli\logs\install.log；服务日志：%ProgramData%\veyl-cli\logs\service.log"

!macro NSIS_HOOK_POSTINSTALL
  IfSilent veylcli_install_skip_silent
  IfFileExists "$INSTDIR\veyl-cli-service.exe" 0 veylcli_install_missing

  veylcli_install_run:
  DetailPrint "安装 veyl-cli 特权服务（需要管理员授权时会弹一次系统确认）"
  ExecWait '"$INSTDIR\veyl-cli-service.exe" --install' $0
  StrCmp $0 "0" veylcli_install_done
  StrCmp $0 "1" veylcli_install_denied
  MessageBox MB_ICONEXCLAMATION|MB_RETRYCANCEL "veyl-cli 特权服务安装没有完成（退出码 $0）。$\r$\n$\r$\n应用其它功能可用，「接管全部流量」暂时不可用。$\r$\n点「重试」再试一次；点「取消」跳过（稍后重跑安装器可以补装）。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}" IDRETRY veylcli_install_run
  Goto veylcli_install_done

  veylcli_install_denied:
    MessageBox MB_ICONEXCLAMATION|MB_RETRYCANCEL "没有拿到管理员授权（系统弹窗被取消或超时）。$\r$\n$\r$\n应用其它功能可用，「接管全部流量」暂时不可用。$\r$\n点「重试」再授权一次；点「取消」跳过（稍后重跑安装器可以补装）。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}" IDRETRY veylcli_install_run
    Goto veylcli_install_done

  veylcli_install_missing:
    MessageBox MB_ICONEXCLAMATION|MB_OK "安装目录里没有 veyl-cli-service.exe，特权服务没有安装。$\r$\n安装包可能不完整，请重新安装。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_install_done

  veylcli_install_skip_silent:
    DetailPrint "静默安装：跳过特权服务注册（稍后以管理员身份运行 veyl-cli-service.exe --install 可补装）"
  veylcli_install_done:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  IfSilent veylcli_service_skip_silent

  ; 代理看门狗从安装目录运行：不停掉它，卸载器删不掉自己的 exe（会留下半个目录）。
  nsExec::ExecToStack '"$SYSDIR\taskkill.exe" /IM veyl-cli-proxy-guard.exe /F'
  Pop $0
  Pop $1

  DetailPrint "检查 veyl-cli 特权服务"
  nsExec::ExecToStack '"$SYSDIR\sc.exe" query VeylCliService'
  Pop $0
  Pop $1
  StrCmp $0 "0" veylcli_service_present
  StrCmp $0 "1060" veylcli_service_done
  Goto veylcli_service_query_failed

  veylcli_service_present:
  ; 优先用安装根里的副本：`--uninstall` 删的是 %ProgramFiles%\veyl-cli 里那份
  ; 服务镜像，自身在安装根，不构成自锁、不用登记重启删除。装根没有时回退到
  ; 服务镜像本身（旧行为，可能留下重启删除）。
  StrCpy $R1 "$INSTDIR\veyl-cli-service.exe"
  IfFileExists "$R1" veylcli_service_run
  StrCpy $R1 "$PROGRAMFILES64\veyl-cli\veyl-cli-service.exe"
  veylcli_service_run:
  IfFileExists "$R1" 0 veylcli_service_missing

  DetailPrint "卸载特权服务（需要管理员权限时会弹一次 UAC）"
  ExecWait '"$R1" --uninstall' $0
  StrCmp $0 "0" veylcli_service_poll
  StrCmp $0 "1" veylcli_service_cancelled
  StrCmp $0 "3" veylcli_service_service_failed
  StrCmp $0 "4" veylcli_service_data_failed
  StrCmp $0 "5" veylcli_service_busy
  Goto veylcli_service_error

  veylcli_service_cancelled:
    MessageBox MB_ICONSTOP|MB_OK "已取消管理员授权，veyl-cli 特权服务没有卸载。$\r$\n$\r$\n请稍后以管理员身份运行：$\r$\n$R1 --uninstall$\r$\n它会停止并删除服务和 %ProgramData%\veyl-cli。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_busy:
    MessageBox MB_ICONEXCLAMATION|MB_OK "另一个 veyl-cli 服务安装/卸载正在进行，本次卸载跳过服务清理。$\r$\n请稍后重新卸载，或手动运行 veyl-cli-service.exe --uninstall。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_service_failed:
    MessageBox MB_ICONEXCLAMATION|MB_OK "停止或删除 veyl-cli 特权服务失败（退出码 3）。$\r$\n服务可能仍在运行并指向旧二进制。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$R1 --uninstall$\r$\n完成后再手动删除 %ProgramData%\veyl-cli。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_data_failed:
    MessageBox MB_ICONEXCLAMATION|MB_OK "veyl-cli 特权服务已删除，但数据目录或二进制清理失败（退出码 4）。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$R1 --uninstall$\r$\n补完清理；若仍失败，请手动删除 %ProgramData%\veyl-cli 与 %ProgramFiles%\veyl-cli。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_error:
    MessageBox MB_ICONEXCLAMATION|MB_OK "veyl-cli 特权服务卸载没有成功（退出码 $0）。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$R1 --uninstall$\r$\n完成后再手动删除 %ProgramData%\veyl-cli。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_poll:
    StrCpy $R0 0
  veylcli_service_poll_loop:
    Sleep 1000
    nsExec::ExecToStack '"$SYSDIR\sc.exe" query VeylCliService'
    Pop $0
    Pop $1
    StrCmp $0 "1060" veylcli_service_done
    IntOp $R0 $R0 + 1
    IntCmp $R0 30 veylcli_service_timeout veylcli_service_poll_loop veylcli_service_poll_loop

  veylcli_service_timeout:
    MessageBox MB_ICONEXCLAMATION|MB_OK "veyl-cli 特权服务没有在 30 秒内卸载完成。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$R1 --uninstall$\r$\n完成后再手动删除 %ProgramData%\veyl-cli。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_query_failed:
    MessageBox MB_ICONEXCLAMATION|MB_OK "查询 veyl-cli 特权服务失败（sc 退出码 $0）。$\r$\n$\r$\n请以管理员身份运行 $SYSDIR\sc.exe query VeylCliService 检查服务状态。$\r$\n$\r$\n${VEYLCLI_LOG_HINT}"
    Goto veylcli_service_done

  veylcli_service_missing:
    MessageBox MB_ICONEXCLAMATION|MB_OK "检测到 veyl-cli 特权服务，但在安装目录和 %ProgramFiles%\veyl-cli 都找不到 veyl-cli-service.exe。$\r$\n$\r$\n请以管理员身份运行 $SYSDIR\sc.exe delete VeylCliService，并手动删除 %ProgramData%\veyl-cli。"
    Goto veylcli_service_done

  veylcli_service_skip_silent:
    DetailPrint "静默卸载：跳过特权服务清理（升级时由新版安装钩子重装并重新钉住）"
    Goto veylcli_service_done

  veylcli_service_done:
!macroend
