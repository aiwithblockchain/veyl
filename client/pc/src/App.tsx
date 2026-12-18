import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

import {
  api,
  connectionApi,
  settingsApi,
  toCommandError,
  type CommandError,
  type ConnectionSnapshot,
  type ConnectMode,
  type NodeDelay,
  type Profile,
  type ProfileDetail,
  type TrafficScope,
} from "./api";
import { ErrorNote } from "./components/ErrorNote";
import { EditProfileDialog } from "./components/EditProfileDialog";
import { HelperPermissionDialog } from "./components/HelperPermissionDialog";
import { ImportDialog } from "./components/ImportDialog";
import { PaneHandle } from "./components/PaneHandle";
import { ProfileDetail as DetailView } from "./components/ProfileDetail";
import { ProfileList } from "./components/ProfileList";
import { Settings } from "./components/Settings";
import { UpdateBanner } from "./components/UpdateBanner";
import { RAIL_MIN } from "./paneLayout";
import { useRailWidth, useViewportWidth } from "./useRailWidth";

/**
 * 列表按创建时间倒序：新加入的排最上面。
 *
 * 存储里是按加入顺序追加的（早的在前），排序放在这里而不是存储层：重命名、
 * 刷新、切换接管方式都不动 `created_at`，所以行不会因为改个名字就跳位置。
 */
function newestFirst(list: Profile[]): Profile[] {
  return [...list].sort((a, b) => b.created_at - a.created_at);
}

/**
 * 这次连接失败，是不是「后台助手没被系统放行」。
 *
 * `HELPER_MISSING` 有两种可能——压根没装，或者装了在等用户批准——所以要再查一次
 * 注册状态；只有确实在等批准才把人往系统设置引，否则会指错路。
 */
async function helperNeedsPermission(error: CommandError): Promise<boolean> {
  if (error.code === "TUN_DENIED") return true;
  if (error.code !== "HELPER_MISSING") return false;
  try {
    return (await settingsApi.get()).helper_status === "requires_approval";
  } catch {
    return false;
  }
}

/**
 * 对账轮询：状态事件是主路径，但事件可能丢失（窗口隐藏时 webview 定时器还会
 * 被系统节流）。只在「界面认为连着」或「最近一次读取失败」时真正发请求，
 * 空闲时保持零开销；后端 `connection_status` 会先向服务端对账再回快照。
 */
const RECONCILE_INTERVAL_MS = 5_000;
/** 读取失败后的恢复窗口：IPC 抖动恢复后必须把界面拉回服务端真值。 */
const RECONCILE_RECOVERY_MS = 60_000;

export default function App() {
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [detail, setDetail] = useState<ProfileDetail | null>(null);
  const [connection, setConnection] = useState<ConnectionSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  /**
   * 详情页那套连接控件的共用锁：连接 / 断开 / 切接管方式 / 切流量范围在飞时置起，
   * 期间连接按钮、接管方式与流量范围、节点行一起按住——这些动作都会动隧道。
   *
   * 订阅数据动作（刷新 / 重命名 / 删除）不进来：主客户端里两者是两条互不相干
   * 的锁（刷新按行独立、连接只看连接状态），一次最长 20 秒的拉取不该把人从
   * 「连接 / 断开」上按住；刷新的进度由 ProfileList 行内的转圈表示。
   */
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const [importing, setImporting] = useState(false);
  /** 正在「编辑信息」的那条配置：只对订阅来源出现这个入口。 */
  const [editingId, setEditingId] = useState<string | null>(null);
  const [view, setView] = useState<"config" | "settings">("config");
  /** 后台助手被系统拦下时弹的引导框。 */
  const [helperGuideOpen, setHelperGuideOpen] = useState(false);
  // 有重试动作时弹层自己轮询、放行后自动继续；没有（启动预查）只做一次性引导。
  const [helperGuideAuto, setHelperGuideAuto] = useState(false);
  // 批准后要重试的动作（连接 / 切模式）：弹层里的轮询一到「已放行」执行一次。
  const helperRetryRef = useRef<(() => void) | null>(null);
  const openHelperGuide = useCallback((retry: (() => void) | null) => {
    helperRetryRef.current = retry;
    setHelperGuideAuto(retry !== null);
    setHelperGuideOpen(true);
  }, []);
  const helperApproved = useCallback(async () => {
    try {
      return (await settingsApi.get()).helper_status === "enabled";
    } catch {
      return false;
    }
  }, []);
  const onHelperReady = useCallback(() => {
    setHelperGuideOpen(false);
    const retry = helperRetryRef.current;
    helperRetryRef.current = null;
    retry?.();
  }, []);
  // 打开导入弹层的那个按钮：关闭（Esc / 取消 / 导入成功）后把焦点还回去。
  const importTrigger = useRef<HTMLElement | null>(null);
  // 对账轮询读它判断「界面是不是认为连着」；不放进 effect 依赖，避免每次
  // 快照更新都重建定时器。
  const connectionRef = useRef<ConnectionSnapshot | null>(null);
  // 读取失败后的恢复窗口终点：即使界面已被翻成未连接，也要再对一段账。
  const reconcileUntilRef = useRef(Date.now() + RECONCILE_RECOVERY_MS);
  // 一次对账可能在后端阻塞（特权探测上限 10 秒），别让定时器叠请求。
  const reconcileBusyRef = useRef(false);
  // 打开着的详情：事件回调是长生命周期监听，直接读 state 会拿到旧值。
  const detailRef = useRef<ProfileDetail | null>(null);
  // 自动刷新触发的详情重取：同一时刻只飞一个，连续事件合并成一次。
  const detailSyncRef = useRef<{ running: boolean; pending: string | null }>({
    running: false,
    pending: null,
  });
  // 本地动作（连接 / 断开 / 切模式）的发起时刻：动作之后发起的对账结果
  // 才允许落到界面上，避免在途的旧快照把命令结果冲掉。
  const localActionAtRef = useRef(0);

  const openImport = (event: MouseEvent<HTMLElement>) => {
    importTrigger.current = event.currentTarget;
    setImporting(true);
  };

  useEffect(() => {
    if (importing) return;
    const target = importTrigger.current;
    importTrigger.current = null;
    if (!target) return;
    if (target.isConnected) {
      target.focus();
    } else {
      // 导入成功后空态的「导入订阅」会随视图卸载，退回左栏固定的「+」。
      document
        .querySelector<HTMLElement>('.rail__head [aria-label="导入订阅"]')
        ?.focus();
    }
  }, [importing]);

  const reload = useCallback(async (preferId?: string | null) => {
    try {
      const [raw, active] = await Promise.all([api.list(), api.active()]);
      const list = newestFirst(raw);
      setProfiles(list);
      const target = preferId ?? active ?? list[0]?.id ?? null;
      setActiveId(target);
      setDetail(target ? await api.detail(target) : null);
      setLoadError(null);
    } catch (failure) {
      setLoadError(await toCommandError(failure));
    } finally {
      setLoading(false);
    }
  }, []);

  // 布局时机同步，避免「详情刚提交、事件紧跟着到达」时监听读到旧值。
  useLayoutEffect(() => {
    detailRef.current = detail;
  }, [detail]);

  // 自动刷新只替换了元数据；节点列表 / 选中节点 / 分流支持都在详情里，得重取一次。
  // 只对「当前打开的那份配置」生效，失败保留旧数据、不额外弹错。
  const refetchDetail = useCallback(async (id: string) => {
    const sync = detailSyncRef.current;
    sync.pending = id;
    if (sync.running) return;
    sync.running = true;
    try {
      while (sync.pending) {
        const target = sync.pending;
        sync.pending = null;
        try {
          const next = await api.detail(target);
          // 期间用户可能已经切走：只在仍停在这份配置时替换。
          setDetail((current) =>
            current && current.profile.id === next.profile.id ? next : current,
          );
        } catch {
          // 重取失败保留旧数据；下一次事件或手动刷新还会再试。
        }
      }
    } finally {
      sync.running = false;
    }
  }, []);

  useEffect(() => {
    void reload();
    connectionApi
      .status()
      .then(setConnection)
      .catch(async (failure) => {
        // 读不到连接状态不是「未连接」：如实说出来，别把它吞成 null。
        // 下一次 IPC 恢复后由对账轮询把真值补回来。
        reconcileUntilRef.current = Date.now() + RECONCILE_RECOVERY_MS;
        setConnection(null);
        setError(await toCommandError(failure));
      });
    const stops: Promise<() => void>[] = [
      listen<ConnectionSnapshot>("connection-changed", (event) => {
        setConnection(event.payload);
        // 连接重新建立（或已经开始重连）时，旧的一次性错误就不再成立；
        // 尤其是托盘触发的失败——它不经过这里的动作函数，没人会去清。
        const state = event.payload.state;
        if (state === "connecting" || state === "connected") {
          setError(null);
        }
      }),
      // 配置/同步状态可能在别处被改动（菜单栏、后台刷新）；订阅它们，
      // 界面才不会停在旧数据上。
      listen("profiles-changed", () => {
        void reload();
      }),
      // 托盘菜单触发的失败：后端会把窗口叫出来并把这个事件推过来。
      listen<CommandError>("action-error", (event) => {
        setError(event.payload);
      }),
      listen<Profile>("sync-changed", (event) => {
        const updated = event.payload;
        setProfiles((current) =>
          current.map((item) => (item.id === updated.id ? updated : item)),
        );
        setDetail((current) =>
          current && current.profile.id === updated.id
            ? { ...current, profile: updated }
            : current,
        );
        // 元数据替换不等于数据更新：节点列表、选中节点、分流支持都在详情里。
        if (detailRef.current?.profile.id === updated.id) {
          void refetchDetail(updated.id);
        }
      }),
    ];
    return () => {
      stops.forEach((stop) => void stop.then((off) => off()));
    };
  }, [reload, refetchDetail]);

  useEffect(() => {
    connectionRef.current = connection;
  }, [connection]);

  // 周期对账：隧道被外部停掉时，服务端要等下一次 status 才发现；窗口隐藏时
  // webview 定时器会被节流，不能只靠事件。这里每 5 秒问一次
  // `connection_status`（后端先对账再回快照），UI 仍只订阅事件与快照。
  useEffect(() => {
    const timer = window.setInterval(() => {
      const phase = connectionRef.current?.state ?? "idle";
      if (phase === "idle" && Date.now() >= reconcileUntilRef.current) return;
      if (reconcileBusyRef.current) return;
      reconcileBusyRef.current = true;
      const requestedAt = Date.now();
      connectionApi
        .status()
        .then((snapshot) => {
          // 请求发出后本地又发起了连接 / 断开：以命令结果为准，丢掉这次旧快照。
          if (requestedAt < localActionAtRef.current) return;
          setConnection(snapshot);
        })
        .catch(() => {
          // 读取失败不是「未连接」：保留上一份快照，拉开恢复窗口继续对账。
          reconcileUntilRef.current = Date.now() + RECONCILE_RECOVERY_MS;
        })
        .finally(() => {
          reconcileBusyRef.current = false;
        });
    }, RECONCILE_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, []);

  const select = async (id: string) => {
    setView("config");
    setActiveId(id);
    setError(null);
    try {
      await api.select(id);
      setDetail(await api.detail(id));
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  };

  const afterImport = async (profile: Profile) => {
    setImporting(false);
    setError(null);
    // 导入就把选中切到这一条，后端 active 也得跟上：托盘「连接」、睡眠唤醒、
    // 启动自动连接读的都是它。只改界面高亮的话，下一次 profiles-changed 会把
    // 高亮弹回后端那条（见 docs/review-2026-12-02.md P1-2）。
    //
    // 这一步失败不能让收尾整段中断（调用方是 `void afterImport(profile)`，
    // 抛出去只会变成没人接的 rejection）：说一句错误，随后照旧重读列表。
    try {
      await api.select(profile.id);
    } catch (failure) {
      setError(await toCommandError(failure));
    }
    // 无参 reload：写成功时后端 active 就是新那条，失败时还是原来那条，
    // 两种情况都落在与后端同源的那一条上。
    await reload();
  };

  // 订阅数据动作（刷新 / 重命名 / 删除）不置 busy：它们改的是列表本身，
  // 不碰隧道，没理由把详情页的连接 / 断开按住（见 busy 的说明）。
  //
  // 刷新也只换数据、不动选中，收尾用无参 reload：界面选中必须跟后端 active
  // 同源（见 docs/review-2026-12-02.md P1-2）。传 id 会把高亮挪到被刷新的那一条；
  // 传 activeId 则更糟——取的是「点刷新那一刻」的旧选中，一次拉取最长 20 秒，
  // 用户中途换行，回来就用旧值把选中压回去。
  const refresh = async (id: string) => {
    setError(null);
    try {
      await api.refresh(id);
      await reload();
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  };

  const rename = async (id: string, name: string) => {
    try {
      await api.rename(id, name);
      if (id === activeId) {
        await reload(id);
      } else {
        setProfiles(newestFirst(await api.list()));
      }
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  };

  const remove = async (id: string) => {
    try {
      await api.remove(id);
      if (id === activeId) setDetail(null);
      await reload(id === activeId ? null : activeId);
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  };

  /**
   * 切到 Tun 模式前、启动时各用一次的预查：只有「装着在等批准」才弹引导。
   *
   * 未注册 / 找不到 / 不支持都照常放行——注册发生在连接路径里，那时系统设置里
   * 还没有可批准的东西，拦下来只会把人导向一个空列表。
   */
  const helperAwaitingApproval = useCallback(
    async (retry: (() => void) | null = null): Promise<boolean> => {
      try {
        const info = await settingsApi.get();
        if (info.helper_status !== "requires_approval") return false;
        openHelperGuide(retry);
        return true;
      } catch {
        // 查不到就不拦：预查是锦上添花，不能因为它挡住正常操作。
        return false;
      }
    },
    [openHelperGuide],
  );

  // 启动预查：当前这套已经是 Tun 模式时，只在「等批准」时弹一次引导。整个会话
  // 只查一次——用户在引导之外另有安排时，不该每次刷新都被拦一遍。
  const startupHelperCheckedRef = useRef(false);
  useEffect(() => {
    if (startupHelperCheckedRef.current) return;
    const mode = detail?.profile.connect_mode;
    if (!mode) return;
    startupHelperCheckedRef.current = true;
    if (mode !== "tun") return;
    void helperAwaitingApproval();
  }, [detail, helperAwaitingApproval]);

  const connect = async () => {
    if (!activeId) return;
    localActionAtRef.current = Date.now();
    setBusy(true);
    setError(null);
    try {
      const snapshot = await connectionApi.connect(activeId);
      setConnection(snapshot);
      // 连接失败被折叠进 `failed` 快照返回（见后端 `connect_profile`），
      // 不抛错：后台助手没放行时同样要弹引导，不能只丢一行错误。
      if (snapshot.state === "failed" && (await helperNeedsPermission(snapshot))) {
        openHelperGuide(() => void connect());
      }
    } catch (failure) {
      const commandError = await toCommandError(failure);
      // 系统没放行后台助手：给引导，而不是丢一行错误了事。
      if (await helperNeedsPermission(commandError)) {
        openHelperGuide(() => void connect());
      } else {
        setError(commandError);
      }
    } finally {
      setBusy(false);
    }
  };

  const disconnect = async () => {
    localActionAtRef.current = Date.now();
    setBusy(true);
    try {
      setConnection(await connectionApi.disconnect());
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  const switchNode = async (tag: string) => {
    if (!activeId) return;
    localActionAtRef.current = Date.now();
    try {
      setConnection(await connectionApi.switchNode(tag, activeId));
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  };

  const setScope = async (scope: TrafficScope) => {
    if (!activeId) return;
    localActionAtRef.current = Date.now();
    setBusy(true);
    setError(null);
    try {
      setConnection(await api.setTrafficScope(activeId, scope));
      // 无参 reload：切范围要断开重连，几秒里用户可能已经换行，
      // 别拿点击那一刻的旧选中压过后端真值。
      await reload();
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  const setMode = async (mode: ConnectMode): Promise<boolean> => {
    if (!activeId) return false;
    // 切到 Tun 模式前先查一次：只在「装着在等批准」时弹引导、模式不动。
    // 后续再连也连不上，先把人送去系统设置比让他白试一次强。
    if (mode === "tun" && (await helperAwaitingApproval(() => void setMode(mode))))
      return false;
    localActionAtRef.current = Date.now();
    setBusy(true);
    setError(null);
    // 只有这次切换真的会断开再重连（当前是已连接）时，失败快照才属于本次切换；
    // 未连接时后端原样返回旧快照，里面可能还留着上次的 failed，不能拿它开引导。
    const wasConnected = connection?.state === "connected";
    try {
      const snapshot = await api.setConnectMode(activeId, mode);
      setConnection(snapshot);
      // 同 setScope：切接管方式会断开重连，收尾用无参 reload，
      // 免得拿旧的选中把用户新切的那条压回去。
      await reload();
      if (snapshot.state === "failed") {
        // 与连接一致：权限类失败弹引导并在放行后重试一次。
        if (wasConnected && (await helperNeedsPermission(snapshot))) {
          // 切模式失败时后端已回滚并断开；放行后重新应用模式，再补一次连接，
          // 否则「自动继续」只把模式换过去、连接仍是断的。
          openHelperGuide(() => {
            void (async () => {
              if (await setMode(mode)) await connect();
            })();
          });
        }
        // 后端失败时已经回滚接管方式，这里返回 false，
        // 详情页不会再提示「已切到 X」。
        return false;
      }
      return true;
    } catch (failure) {
      setError(await toCommandError(failure));
      return false;
    } finally {
      setBusy(false);
    }
  };

  /** 本次会话里已经自动测过的配置：进入详情页只自动跑一次。 */
  const autoTestedRef = useRef(new Set<string>());

  const testNodes = async (silent = false): Promise<NodeDelay[]> => {
    if (!activeId) return [];
    try {
      return await api.testNodes(activeId);
    } catch (failure) {
      // 自动测速失败不打扰用户；手动点的那次才弹错误条。
      if (!silent) setError(await toCommandError(failure));
      throw failure;
    }
  };

  const pickFile = async (): Promise<string | null> => {
    const chosen = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "sing-box 配置", extensions: ["json"] }],
    });
    return typeof chosen === "string" ? chosen : null;
  };

  /**
   * 「编辑信息」的目标配置。
   *
   * 按 id 从当前列表里现取：拉取最长 20 秒，这期间它可能被改名甚至删掉——
   * 借用一份旧快照只会把过期的名字显示出去，删掉了就顺手把这个弹层收掉。
   */
  const editing = profiles.find((item) => item.id === editingId) ?? null;

  const rail = useRailWidth(useViewportWidth());
  const shellStyle = { "--rail-w": `${rail.rail}px` } as CSSProperties;

  return (
    <div className="shell" style={shellStyle}>
      <ProfileList
        profiles={profiles}
        activeId={activeId}
        onSelect={(id) => void select(id)}
        onImport={openImport}
        onRefresh={(id) => refresh(id)}
        onRename={(id, name) => void rename(id, name)}
        onEdit={setEditingId}
        onDelete={(id) => void remove(id)}
        settingsActive={view === "settings"}
        onOpenSettings={() => setView("settings")}
      />

      <PaneHandle
        label="调整列表宽度"
        controls="config-rail"
        value={rail.rail}
        min={RAIL_MIN}
        max={rail.railMax}
        dragging={rail.dragging}
        {...rail.handleProps}
      />

      <main className="main">
        {/* 更新条不属于任何 destination：连接首页与设置页都要看得见。 */}
        <UpdateBanner />
        {view === "settings" ? (
          <div className="settings-page">
            {/* 托盘触发的失败在设置页也要看得见，不能只挂在配置视图上。 */}
            <ErrorNote error={error} />
            <Settings connection={connection} onBack={() => setView("config")} />
          </div>
        ) : (
          <div className="page">
            <ErrorNote error={error} />
            {loading ? null : loadError ? (
              <div className="empty">
                <h1 className="empty__title">读不到配置列表</h1>
                <p className="empty__body">{loadError.message}</p>
                <button type="button" className="btn" onClick={() => void reload()}>
                  重新读取
                </button>
              </div>
            ) : !detail ? (
              <div className="empty">
                <h1 className="empty__title">还没有配置</h1>
                <p className="empty__body">
                  粘贴主客户端给出的订阅链接
                  <br />
                  或者导入一份本地的 sing-box 配置文件。
                </p>
                <button
                  type="button"
                  className="btn btn--primary"
                  onClick={openImport}
                >
                  导入订阅
                </button>
              </div>
            ) : (
              <DetailView
                detail={detail}
                busy={busy}
                connection={connection}
                onConnect={() => void connect()}
                onDisconnect={() => void disconnect()}
                onSwitchNode={(tag) => void switchNode(tag)}
                onSetScope={(scope) => void setScope(scope)}
                onSetMode={(mode) => setMode(mode)}
                onTestNodes={testNodes}
                autoTested={autoTestedRef}
                guideOpen={helperGuideOpen}
              />
            )}
          </div>
        )}
      </main>

      {importing ? (
        <ImportDialog
          onClose={() => setImporting(false)}
          onImported={(profile) => void afterImport(profile)}
          importUrl={api.importUrl}
          pickFile={pickFile}
          findDuplicateUrl={api.findDuplicateUrl}
          findDuplicate={api.findDuplicateFile}
          importFile={api.importFile}
        />
      ) : null}

      {editing ? (
        <EditProfileDialog
          profile={editing}
          save={api.editUrl}
          findDuplicateUrl={api.findDuplicateUrl}
          onSaved={() => {
            setEditingId(null);
            // 无参 reload：改的是某一条的信息，不是「切到那一条」。传 id 会把选中
            // 从当前那条挪到被编辑的那条，而后端 active 没动——下一次
            // profiles-changed 再按后端把它弹回去（同刷新，见 P1-2）。
            void reload();
          }}
          onClose={() => setEditingId(null)}
        />
      ) : null}

      <HelperPermissionDialog
        open={helperGuideOpen}
        onClose={() => {
          helperRetryRef.current = null;
          setHelperGuideOpen(false);
        }}
        onOpenSettings={() => settingsApi.openLoginItems()}
        isApproved={helperGuideAuto ? helperApproved : undefined}
        onReady={helperGuideAuto ? onHelperReady : undefined}
      />
    </div>
  );
}
