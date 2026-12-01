import type { AgentBridge, NodeRotateCredentialsResult } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";

/** Host 的 `node_rotate_credentials` 返回值（与 be-desktop 约定的形状）。 */
export type RotateCredentialsResult = NodeRotateCredentialsResult;

export type RotateCredentialsReason =
  | "agent_token_unavailable"
  | "agent_tls_untrusted"
  | "agent_token_rejected"
  | "agent_tool_failed"
  | "agent_timeout"
  | "agent_unreachable"
  | "agent_bad_response"
  | "UNSUPPORTED";

const REASONS = new Set<string>([
  "agent_token_unavailable",
  "agent_tls_untrusted",
  "agent_token_rejected",
  "agent_tool_failed",
  "agent_timeout",
  "agent_unreachable",
  "agent_bad_response",
  "UNSUPPORTED",
]);

/** 详情页唯一的调用点：Host 换实现只需要提供 `nodeRotateCredentials`。 */
export async function rotateNodeCredentials(
  bridge: AgentBridge,
  serverId: string,
): Promise<RotateCredentialsResult> {
  const command = bridge.nodeRotateCredentials;
  if (!command) {
    throw { code: "UNSUPPORTED", message: "", retryable: false };
  }
  return command.call(bridge, serverId);
}

/** 失败原因：后端可能把它放在 details.reason、message 或 code 里。 */
export function rotateFailureReason(error: unknown): RotateCredentialsReason | null {
  const problem = toBridgeError(error);
  const candidates = [problem.details?.reason, problem.message, problem.code];
  for (const value of candidates) {
    if (typeof value === "string" && REASONS.has(value)) {
      return value as RotateCredentialsReason;
    }
  }
  return null;
}

/** 超时后第一次刷新凭据：节点侧的冻结报告由后台 tick 重发，控制面接受后本地才能同步到新端口。 */
export const ROTATE_TIMEOUT_REFRESH_MS = 30_000;
/** 第二次（也是最后一次）补刷：两次有界，不无限循环。 */
export const ROTATE_TIMEOUT_REFRESH_RETRY_MS = 120_000;

type RefreshTimer = ReturnType<typeof setTimeout>;

interface RefreshSchedule {
  timers: RefreshTimer[];
  firstPending: boolean;
  onFirstAttemptFinished?: () => void;
  cancel: () => void;
}

/** 同一台服务器只留一组定时器：重复超时先清旧的再排，避免叠加。 */
const REFRESH_SCHEDULES = new Map<string, RefreshSchedule>();

/**
 * 超时后刷新凭据，**只刷新凭据，不重试轮换**：失败后 30 秒一次、120 秒再补一次。
 *
 * 返回取消函数；定时器不随组件卸载取消（它修的是全局状态）。控制面还没确认时
 * 静默失败，成功但端口没变也静默。`onFirstAttemptFinished` 在第一次（30 秒）
 * 无论成败后调用一次，供界面解锁按钮。
 */
export function scheduleCredentialRefresh(
  bridge: AgentBridge,
  serverId: string,
  onRefreshed: () => void,
  onFirstAttemptFinished?: () => void,
): () => void {
  // 旧的同服调度先取消；取消会把它的首次完成回调补发，别让等它解锁的界面卡死。
  REFRESH_SCHEDULES.get(serverId)?.cancel();

  const schedule = {} as RefreshSchedule;
  schedule.timers = [];
  schedule.firstPending = true;
  schedule.onFirstAttemptFinished = onFirstAttemptFinished;
  schedule.cancel = () => {
    for (const timer of schedule.timers) clearTimeout(timer);
    schedule.timers = [];
    if (REFRESH_SCHEDULES.get(serverId) === schedule) {
      REFRESH_SCHEDULES.delete(serverId);
    }
    finishFirst();
  };

  const finishFirst = () => {
    if (!schedule.firstPending) return;
    schedule.firstPending = false;
    schedule.onFirstAttemptFinished?.();
  };
  const refresh = (first: boolean) => {
    void (async () => {
      try {
        await bridge.myServerCredentials(serverId);
        onRefreshed();
      } catch {
        // 控制面还没确认这次轮换：静默，等后台 tick 重发后再刷。
      } finally {
        if (first) finishFirst();
      }
    })();
  };

  schedule.timers.push(setTimeout(() => refresh(true), ROTATE_TIMEOUT_REFRESH_MS));
  schedule.timers.push(
    setTimeout(() => refresh(false), ROTATE_TIMEOUT_REFRESH_RETRY_MS),
  );
  REFRESH_SCHEDULES.set(serverId, schedule);
  return schedule.cancel;
}
