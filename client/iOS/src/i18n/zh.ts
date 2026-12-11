import type { CommandError } from "../types";

/** 品牌名集中在这里；界面文案不要再写死。 */
const BRAND = "veyl-cli";

/**
 * 界面文案的唯一出处。当前只有中文；接入多语言时在这里加语言表，
 * 组件只从 `zh` 取词，不写死句子。
 */
export const zh = {
  appName: BRAND,

  status: {
    idle: "未连接",
    connecting: "正在连接",
    requestingPermission: "等待授权…",
    installingProfile: "安装配置中…",
    connected: "已连接",
    disconnecting: "断开中…",
    switching: "切换中…",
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
    cancel: "取消",
    close: "关闭",
    delete: "删除",
  },

  tabs: {
    home: "主页",
    settings: "设置",
  },

  home: {
    configFallback: "还没有配置",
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

  /** 首次启动的数据使用说明。事实口径以客户端实现与控制面记录为准。 */
  dataNotice: {
    title: "数据使用说明",
    lead: "开始使用前，先了解我们如何处理你的数据。",
    facts: [
      "订阅链接与访问令牌只保存在本机（钥匙串）；配置与偏好也存本机。",
      "导入或刷新配置时，应用会带着设备类型与应用版本（veyl-ios/x.y.z）向你填写的订阅地址发起请求，请求本身包含你的 IP 地址；这些信息用于下发和更新你的配置。",
      "Veyl 的订阅服务会记录请求时间与结果，用于排查故障和限制滥用。",
      "被代理的流量会经订阅里的节点服务器转发；智能模式下，国内与内网流量直连。",
    ],
    promise:
      "我们不会出售你的数据，也不会将其用于提供本服务之外的目的；除你填写的订阅地址外，不会向第三方披露。",
    accept: "开始使用",
  },

  settings: {
    title: "设置",
    configSection: "配置",
    lastSync: (text: string) => `上次同步 ${text}`,
    neverSynced: "从未同步",
    autoRefreshLabel: "自动刷新",
    autoRefreshHint:
      "打开 App 或回到前台时检查一次，距上次同步超过设定时间就刷新；后台不会定时刷新。",
    refreshInterval: (minutes: number) => `每 ${minutes / 60} 小时`,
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
    current: "当前",
    nameLabel: "配置名称",
    loadFailedTitle: "读不到配置列表",
    reimport: "导入新链接",
    refreshLiveHint: "已刷新，重连后生效。",
    meta: (count: number) => `${count} 个节点`,
    deleteTitle: (name: string) => `删除「${name}」？`,
    deleteConfirm: "删除后本机副本与已保存的链接都会消失。",
    deleteConfirmConnected:
      "删除后本机副本与已保存的链接都会消失，当前连接会断开。",
    sync: {
      ok: "已同步",
      failed: "上次同步失败",
      unauthorized: "链接已失效",
      never: "配置文件不参与同步",
    } satisfies Record<string, string>,
    emptyTitle: "还没有配置",
    emptyBody: "粘贴主客户端给出的订阅链接，导入后就能连接。",
  },

  importSheet: {
    title: "导入配置",
    body: "粘贴主客户端给出的订阅链接。链接里带令牌，导入后只保存在本机的密钥里。",
    veylOnly: "仅支持 Veyl 订阅链接",
    label: "订阅链接",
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
    timeoutError: "测速超时。",
    missingResult: "没有返回这个节点的结果。",
    invalidResult: "没有返回延迟值。",
    test: "测速",
    retest: "重测",
    retestMerged: (text: string) => `${text} · 重测`,
    testAria: (name: string, retest: boolean) =>
      `${retest ? "重测" : "测速"}：${name}`,
  },
} as const;

export function syncLabel(state: keyof typeof zh.profiles.sync): string {
  return zh.profiles.sync[state];
}
