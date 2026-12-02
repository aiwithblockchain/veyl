; Veyl 的 NSIS 安装钩子（Tauri v2 `bundle.windows.nsis.installerHooks`）。
;
; 安装阶段**不**碰后台服务：currentUser 安装不弹 UAC；首次切到「全部流量」
; 时由应用调用 tun_service::install_tun_service 提权安装。
;
; 卸载阶段在删文件之前清理服务：
;   1. `sc query` 返回 1060（服务不存在）→ 直接跳过，不弹 UAC；
;      其它非 0 退出码提示用户，不静默当作「没装」；
;   2. 服务存在 → 先把 veyl-service.exe 复制到 %TEMP%\veyl-service-uninstall.exe，
;      再从副本 `ExecWait` 运行 --uninstall：从 %ProgramFiles%\Veyl 里运行的进程
;      删不掉自己的镜像，只能登记重启删除；从 %TEMP% 副本运行则安装目录通常当次可删；
;      源二进制优先用 %ProgramFiles%\Veyl 下已安装的副本，缺失才回退 $INSTDIR；
;      复制/改名失败退回直接运行原路径（旧行为，可能留下重启删除）；
;      `--uninstall` 自己用 UAC 重新拉起（不是管理员时），NSIS 只等退出码；
;   3. 成功后轮询 sc query 直到服务从 SCM 消失（最多 30 秒）；
;   4. 取消 UAC（退出码 1）或其它失败 → 明确提示，并把服务二进制复制到
;      %TEMP%\veyl-service-uninstall.exe 供用户手动完成清理，保留
;      %ProgramData%\Veyl；复制失败时提示手工运行安装目录里的 exe。
;   5. 静默卸载（自动更新复用旧卸载器）先跳过服务清理，避免无界面时弹 UAC
;      卡死；这是已知限制，真机确认后再处理。
;
; 所有系统命令都用绝对路径（$SYSDIR\sc.exe），不依赖 PATH。

!define VEYL_LOG_HINT "日志：%ProgramData%\Veyl\logs\install.log（缺失时看 %ProgramData%\Veyl-install.log 或 %TEMP%\veyl-install.log）；卸载后的副本：%ProgramData%\Veyl-uninstall-*.log"
;
; `--uninstall` 自己负责：停服务 → 清 sing-box → 删 Wintun → 清系统代理与
; DNS 缓存 → 删 %ProgramFiles%\Veyl 与 %ProgramData%\Veyl。

; 失败兜底：把正在运行的服务二进制复制到 %TEMP%，再改名。
; 源不存在时（例如从 %TEMP% 副本执行的卸载已删掉安装目录镜像）保留现有
; %TEMP% 副本并直接返回调用处；源与现有副本都不存在才跳 veyl_service_copy_failed。
; 宏内标签必须逐实例唯一，由调用方传入 tag。
!macro VeylCopyUninstallFallback tag
  IfFileExists "$R1" 0 ${tag}_source_missing
  Delete "$TEMP\veyl-service-uninstall.exe"
  ClearErrors
  CopyFiles /SILENT "$R1" "$TEMP"
  IfErrors veyl_service_copy_failed
  ClearErrors
  Rename "$TEMP\veyl-service.exe" "$TEMP\veyl-service-uninstall.exe"
  IfErrors veyl_service_copy_failed
  Goto ${tag}_done
  ${tag}_source_missing:
  IfFileExists "$TEMP\veyl-service-uninstall.exe" 0 veyl_service_copy_failed
  ${tag}_done:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "检查 Veyl 后台服务"
  nsExec::ExecToStack '"$SYSDIR\sc.exe" query VeylService'
  Pop $0
  Pop $1
  StrCmp $0 "0" veyl_service_present
  StrCmp $0 "1060" veyl_service_done
  Goto veyl_service_query_failed

  veyl_service_present:
  IfSilent veyl_service_skip_silent

  StrCpy $R1 "$INSTDIR\veyl-service.exe"
  IfFileExists "$PROGRAMFILES64\Veyl\veyl-service.exe" 0 veyl_service_run
    StrCpy $R1 "$PROGRAMFILES64\Veyl\veyl-service.exe"
  veyl_service_run:
  IfFileExists "$R1" 0 veyl_service_missing

  ; 正常路径：先把服务二进制复制到 %TEMP% 再从副本执行 --uninstall。直接从
  ; 安装目录运行会锁住镜像、只能登记重启删除；从 %TEMP% 副本运行则
  ; %ProgramFiles%\Veyl 通常当次卸载即可删除。复制或改名任一步失败，退回直接
  ; 运行原路径（旧行为，仍能卸载，可能留下重启删除），不走复制失败弹窗。
  StrCpy $R2 "$R1"
  Delete "$TEMP\veyl-service-uninstall.exe"
  ClearErrors
  CopyFiles /SILENT "$R1" "$TEMP"
  IfErrors veyl_service_exec
  ClearErrors
  Rename "$TEMP\veyl-service.exe" "$TEMP\veyl-service-uninstall.exe"
  IfErrors veyl_service_exec
  StrCpy $R2 "$TEMP\veyl-service-uninstall.exe"

  veyl_service_exec:
  DetailPrint "卸载后台服务（需要管理员权限时会弹一次 UAC）"
  ExecWait '"$R2" --uninstall' $0
  StrCmp $0 "0" veyl_service_poll
  StrCmp $0 "1" veyl_service_cancelled
  StrCmp $0 "3" veyl_service_service_failed
  StrCmp $0 "4" veyl_service_data_failed
  StrCmp $0 "5" veyl_service_busy
  Goto veyl_service_error

  veyl_service_cancelled:
    !insertmacro VeylCopyUninstallFallback veyl_copy_cancelled
    MessageBox MB_ICONSTOP|MB_OK "已取消管理员授权，Veyl 后台服务没有卸载。$\r$\n$\r$\n请稍后以管理员身份运行：$\r$\n$TEMP\veyl-service-uninstall.exe --uninstall$\r$\n它会停止并删除服务和 %ProgramData%\Veyl。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_busy:
    MessageBox MB_ICONEXCLAMATION|MB_OK "另一个 Veyl 后台服务安装/卸载正在进行，本次卸载跳过服务清理。$\r$\n请稍后重新卸载，或手动运行 veyl-service.exe --uninstall。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_service_failed:
    !insertmacro VeylCopyUninstallFallback veyl_copy_service_failed
    MessageBox MB_ICONEXCLAMATION|MB_OK "停止或删除 Veyl 后台服务失败（退出码 3）。$\r$\n服务可能仍在运行并指向旧二进制。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$TEMP\veyl-service-uninstall.exe --uninstall$\r$\n完成后再手动删除 %ProgramData%\Veyl。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_data_failed:
    !insertmacro VeylCopyUninstallFallback veyl_copy_data_failed
    MessageBox MB_ICONEXCLAMATION|MB_OK "Veyl 后台服务已删除，但数据目录或二进制清理失败（退出码 4）。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$TEMP\veyl-service-uninstall.exe --uninstall$\r$\n补完清理；若仍失败，请手动删除 %ProgramData%\Veyl 与 %ProgramFiles%\Veyl。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_error:
    !insertmacro VeylCopyUninstallFallback veyl_copy_error
    MessageBox MB_ICONEXCLAMATION|MB_OK "Veyl 后台服务卸载没有成功（退出码 $0）。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$TEMP\veyl-service-uninstall.exe --uninstall$\r$\n完成后再手动删除 %ProgramData%\Veyl。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_poll:
    StrCpy $R0 0
  veyl_service_poll_loop:
    Sleep 1000
    nsExec::ExecToStack '"$SYSDIR\sc.exe" query VeylService'
    Pop $0
    Pop $1
    StrCmp $0 "1060" veyl_service_done
    IntOp $R0 $R0 + 1
    IntCmp $R0 30 veyl_service_timeout veyl_service_poll_loop veyl_service_poll_loop

  veyl_service_timeout:
    !insertmacro VeylCopyUninstallFallback veyl_copy_timeout
    MessageBox MB_ICONEXCLAMATION|MB_OK "Veyl 后台服务没有在 30 秒内卸载完成。$\r$\n$\r$\n请以管理员身份运行：$\r$\n$TEMP\veyl-service-uninstall.exe --uninstall$\r$\n完成后再手动删除 %ProgramData%\Veyl。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_skip_silent:
    DetailPrint "静默卸载：跳过后台服务清理（已知限制，安装包静默升级依赖旧卸载器）"
    Goto veyl_service_done

  veyl_service_query_failed:
    MessageBox MB_ICONEXCLAMATION|MB_OK "查询 Veyl 后台服务失败（sc 退出码 $0）。$\r$\n$\r$\n请以管理员身份运行 $SYSDIR\sc.exe query VeylService 检查服务状态。$\r$\n$\r$\n${VEYL_LOG_HINT}"
    Goto veyl_service_done

  veyl_service_copy_failed:
    MessageBox MB_ICONSTOP|MB_OK "复制 veyl-service.exe 到临时目录失败。$\r$\n$\r$\n请先以管理员身份运行：$\r$\n$PROGRAMFILES64\Veyl\veyl-service.exe --uninstall$\r$\n若该文件不存在：卸载完成后安装目录会被删除，请在此之前把安装目录里的 veyl-service.exe 复制到别处，再以管理员身份运行该副本 --uninstall，并手动删除 %ProgramData%\Veyl。"
    Goto veyl_service_done

  veyl_service_missing:
    MessageBox MB_ICONEXCLAMATION|MB_OK "检测到 Veyl 后台服务，但在 $PROGRAMFILES64\Veyl 和 $INSTDIR 都找不到 veyl-service.exe。$\r$\n$\r$\n请以管理员身份运行 $SYSDIR\sc.exe delete VeylService，并手动删除 %ProgramData%\Veyl。"

  veyl_service_done:
!macroend
