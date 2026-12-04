import type { CommandError } from "../types";

/** 品牌名集中在这里；界面文案不要再写死。 */
const BRAND = "veyl";

/**
 * 界面文案的唯一出处。当前只有中文；接入多语言时在这里加语言表，
 * 组件只从 `zh` 取词，不写死句子。
 */
export const zh = {
  appName: BRAND,

  status: {
    idle: "未连接",
    connecting: "连接中",
    requestingPermission: "等待授权…",
    installingProfile: "安装配置中…",
    connected: "已连接",
    disconnecting: "断开中",
    switching: "切换中",
    failed: "连接失败",
  },

  actions: {
    connect: "连接 VPN",
    disconnect: "断开 VPN",
    import: "导入",
    importing: "导入中…",
    importSubscription: "导入订阅",
    rename: "重命名",
    retry: "重试",
    reload: "重新读取",
    dismiss: "知道了",
    back: "返回",
    cancel: "取消",
    close: "关闭",
    delete: "删除",
    confirmDelete: "确认删除",
  },

  tabs: {
    home: "主页",
    settings: "设置",
  },

  home: {
    configFallback: "还没有配置",
    configAria: (name: string) => `当前配置：${name}`,
    configEmptyAria: "选择配置",
    unauthorizedReason:
      "这套配置暂时无法同步；已有节点与当前连接不受影响。",
    unauthorizedHint:
      "导入新链接会新增一套配置；当前配置与连接都保留，可以先断开或继续使用已有节点。",
    accountBlockedHint: "账户恢复后刷新配置即可继续同步。",
    zeroNodesHint:
      "这套配置没有可用节点。可以先刷新配置，或导入新的订阅链接。",
    notificationDenied:
      "通知被拒，连接状态不会常驻通知栏，可在设置里开启。",
    refreshAria: "刷新当前配置",
    nodeCaption: "当前节点",
    currentConnection: "当前连接",
    viewedConfig: "查看的配置",
    nodeSwitchAria: (name: string) => `当前节点：${name}，点击切换`,
    nodeHint: "选择节点",
    nodeCountHint: (count: number) => `${count} 个节点`,
    viewNodes: "查看节点",
    switchNode: "切换节点",
    nodeEntryAria: (caption: string, name: string, more: string) =>
      `${caption}：${name}，${more}`,
  },

  settings: {
    title: "设置",
    configSection: "配置",
    notifications: "通知",
    notificationTitle: "连接通知",
    notificationGranted: "已允许，连接时会在通知栏显示常驻状态。",
    notificationDenied:
      "未允许。通知被拒不影响连接，只是看不到常驻状态。",
    notificationUnsupported: "当前系统版本无需单独授权。",
    notificationUnknown: "无法读取通知权限状态，请到系统设置查看。",
    openSystemSettings: "去系统设置",
    openSettingsFailed: "没能打开系统设置，请手动到系统设置里允许通知。",
    versionTitle: "版本",
    license: "内核 sing-box，GPL-3.0。源码：github.com/SagerNet/sing-box。",
    disclaimer: "与上游项目无关联。",
    alwaysOnTitle: "常驻 VPN",
    alwaysOnBody:
      "可在系统设置里把 veyl 设为「始终开启的 VPN」；开机或重启后会恢复上次连接。不需要时在系统设置里关闭。",
    alwaysOnPath: "入口通常在系统设置 → 连接（或网络和互联网）→ VPN。",
    lastSync: (text: string) => `上次同步 ${text}`,
    neverSynced: "从未同步",
    autoRefresh: "前台超过 60 分钟自动刷新一次",
    refreshed: "已刷新。",
    about: "关于",
    selectConfig: "选择配置",
    manage: "管理配置",
    importNew: "导入新配置",
  },

  common: {
    loading: "正在读取配置…",
    connectionLoading: "正在读取连接状态…",
    processing: "处理中…",
  },

  connection: {
    switchRecovered: "切换失败，已回退，连接仍在。",
    switched: (name: string) => `已切换到 ${name}`,
    selected: (name: string) => `已选择 ${name}，下次连接生效`,
  },

  errors: {
    unknown: {
      code: "INTERNAL",
      message: "操作失败。",
      reason: "发生了未预期的错误。",
      hint: "重试一次；仍然失败就重启 App。",
    } satisfies CommandError,
  },

  hero: {
    label: "连接状态",
    duration: "连接时长",
    connectingNote: "正在建立隧道…",
    permissionNote: `在系统弹窗里允许 ${BRAND} 添加 VPN 配置。`,
    installNote: "首次连接需要保存一份系统 VPN 配置。",
    switchNote: "正在重启隧道…",
    otherConnection: (name: string) => `当前连接：${name}`,
  },

  profiles: {
    moreAria: (name: string) => `${name} 的更多操作`,
    refreshAria: (name: string) => `刷新「${name}」`,
    refresh: "刷新",
    current: "当前",
    nameLabel: "配置名称",
    loadFailedTitle: "读不到配置列表",
    reimport: "导入新链接",
    refreshLiveHint: "已刷新，重连后生效。",
    meta: (count: number) => `${count} 个节点`,
    deleteConfirm: "删除后本机副本与已保存的链接都会消失。",
    deleteConfirmConnected:
      "删除后本机副本与已保存的链接都会消失，当前连接会断开。",
    deleteBusyHint: "连接状态切换中，稍后再试。",
    sync: {
      ok: "已同步",
      failed: "上次同步失败",
      unauthorized: "链接已失效",
      never: "不参与同步",
    } satisfies Record<string, string>,
    emptyTitle: "还没有配置",
    emptyBody: "粘贴主客户端给出的订阅链接，导入后就能连接。",
  },

  importSheet: {
    title: "导入配置",
    body: "粘贴主客户端给出的订阅链接。链接里带令牌，导入后只保存在本机的密钥里。",
    label: "订阅链接",
    paste: "粘贴",
    pasteEmpty: "剪贴板里没有链接。",
    pasteFailed: "读取剪贴板失败，请手动粘贴。",
    // 链接里的 veyl 是协议凭据用户名，不是品牌名，不能改成 veyl-cli。
    placeholder: "https://veyl:…@主机/v1/mobile/profile",
    success: (name: string) => `已导入「${name}」`,
    successReplacement: (name: string) =>
      `已新增「${name}」，如需替换请删除旧配置。`,
    errors: {
      invalidLink: {
        code: "INVALID_SUBSCRIPTION_URL",
        message: "链接格式不对。",
        reason: "订阅链接必须是以 https://veyl:… 开头的地址。",
        hint: "在桌面端「我的服务器」左栏复制订阅链接（需登录，且至少有一台节点就绪），再回来粘贴。",
      } satisfies CommandError,
    },
  },

  nodes: {
    title: "节点",
    loading: "正在读取节点…",
    empty: "这套配置里没有可用节点。",
  },

  speed: {
    untested: "未测速",
    testing: "测速中…",
    unavailable: "不可用",
    timeout: "超时",
    failed: "测速失败",
    unavailableError: "节点不可用。",
    testAll: "全部测速",
    progress: (done: number, total: number) => `已测 ${done}/${total}`,
    cancel: "取消",
    fastest: (name: string) => `最快 ${name} · 切换`,
    fasterSwitch: (name: string) => `更快：${name} · 切换最快`,
    ignore: "忽略",
    lastTestedAgo: (text: string) => `上次测得 · ${text}`,
    autoTestHintOff: "连接后自动测速",
    connectToTest: "连接后可测速。",
    timeoutError: "测速超时。",
    missingResult: "没有返回这个节点的结果。",
    invalidResult: "没有返回延迟值。",
    test: "测速",
    retest: "重测",
    retestMerged: (text: string) => `${text} · 重测`,
    testAria: (name: string, retest: boolean) =>
      `${retest ? "重测" : "测速"}：${name}`,
  },

  /** Android 专用短文案；与 iOS 共用键但措辞不同的都放这里。 */
  android: {
    connect: "连接",
    disconnect: "断开",
    retry: "重新连接",
    importSubscription: "导入订阅链接",
    startingService: "正在建立隧道…",
    permissionNote: "在系统弹窗里允许 veyl 使用 VPN。",
    switching: "正在切换节点…",
    swapNode: "换节点",
    nodeUntested: "未测",
    nodeUnreachable: "测不通",
    lastLatency: (value: string) => `上次 ${value}`,
    nodeLabel: "节点",
    nodeLoading: "读取中…",
    nodeUnselected: "未选择",
    nodeNone: "没有可用节点",
    scopeLabel: "流量范围",
    scopeSmart: "智能",
    scopeGlobal: "全局",
  },
} as const;

export function syncLabel(state: keyof typeof zh.profiles.sync): string {
  return zh.profiles.sync[state];
}
