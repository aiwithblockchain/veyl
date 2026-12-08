# 全量测试「偶发失败」排查：焦点断言一族

> 日期：2026-12-08
> 状态：**已拍板并落地（2026-12-08）：方案 B（聚焦改 useLayoutEffect）**，边界与实施记录见文末「拍板结论」。
> 复现命令在文末，可直接跑。

---

## 1. 结论摘要

全量 `vitest run` 偶尔挂一两条、重跑就绿的现象，**绝大多数是同一族问题**：

> **焦点是在被动 `useEffect` 里落的，而用例在「DOM 已更新」之后就同步断言焦点。**

落焦点的时机不由用例掌握（React 把被动 effect 排在提交之后的另一个任务里），于是同一个用例时绿时红。

三条事实：

| | 结论 |
|---|---|
| 家族可复现吗 | **可以**。CPU 过度订阅下 40 轮摇出 2–3 次（见 §2） |
| 个别成员稀有吗 | **极稀有**。`App.shell.test.tsx` 那条 **130 余轮全量**一次没撞上 |
| 是测试问题还是产品问题 | **两者都沾**。见 §4 —— 中间存在一段「DOM 已更新、焦点尚未落」的可观测窗口 |

---

## 2. 观察到的失败样本

除最后一条外，**全部都不是超时**（几十到一百多毫秒就失败），说明是断言当场不成立，不是「等不够」。

| 文件 | 用例 | 耗时 | 出现条件 |
|---|---|---|---|
| `components/MyServerTopUp.test.tsx` | 打开收银台：面板不关，档位整块换成等待块 | — | 加压 10 轮 **2 次** |
| `components/BillingLedgerTable.test.tsx` | 显示更多每次 +100，焦点落到新出现的第一行 | 164ms | 过度订阅 40 轮 1 次 |
| `components/AccountSurface.test.tsx` | 充值成功打开收银台：面板留着就地等待，主按钮让位 | 98ms | 同上 |
| `components/AccountSurface.test.tsx` | 有邀请奖励时摘要多一段「邀请奖励」… | 70ms | 同上 |
| `components/MyServerWizard.test.tsx` | 只有 6 天费用：不下单，先弹确认层… | 62 / 68ms | 同上（2 次） |
| `App.shell.test.tsx` | 余额不足弹层按 Esc 只关弹层…焦点回到创建 | 47ms | **未加压**的自然跑 1 次（130 余轮仅此 1 次） |
| `App.settings.test.tsx` | 手动添加落到当前配置，主界面节点数随之变化 | **1040ms** | 只在 CPU 被榨干时；**属另一类，见 §5** |

---

## 3. 两个已定性的机制

### 3.1 MyServerTopUp：等的是回调，焦点在 effect 里

```tsx
// 产品代码
setCheckout({ … });      // 触发重渲染
closeInvitePrompt();
onCheckoutOpened();      // ← 同步回调
```
```tsx
// 用例等的是回调
await waitFor(() => expect(onCheckoutOpened).toHaveBeenCalledTimes(1));
…
expect(document.activeElement).toBe(wait);   // ← 此刻 effect 可能还没跑
```
落焦点在 `useEffect(() => { if (waiting) waitingRef.current?.focus(); }, [waiting])`。
加压下 10 轮挂 2 轮，失败时 `activeElement` 是 **`<body>`**。

### 3.2 BillingLedgerTable：DOM 已经更新，焦点还没落

失败现场（过度订阅下）：
```
351| fireEvent.click(screen.getByRole("button", { name: "显示更多" }));
352| expect(rows()).toHaveLength(140);          ← 过了：140 行已经渲染
353| expect(document.activeElement?.getAttribute("data-entry-id")).toBe("e41");
     received: null                             ← 焦点还没落上去
```

```tsx
// 产品代码：焦点在被动 effect 里
useEffect(() => {
  const id = pendingFocusRef.current;
  if (!id) return;
  pendingFocusRef.current = null;
  bodyRef.current?.querySelector(`tr[data-entry-id="${id}"]`)?.focus();
}, [visible]);
```

---

## 4. 一个反直觉的发现（建议重点看）

排查中我们一直用一个前提来判断哪些用例「安全」：

> `fireEvent` 被 `act` 包着，React 会在 act 结束时同步冲刷被动 effect，所以 `fireEvent` 之后同步断言是安全的。

**§3.2 的现场推翻了它** —— 那是 `fireEvent.click`，DOM 也确实更新了（140 行数得出来），但 effect 里的 `focus()` 还没执行。

也就是说，产品里存在一段**可观测的中间态：界面已经更新、焦点还没跟上**。这不只是测试脆弱性问题：

- 测试侧的表现就是本次这一族的偶发失败；
- 用户侧的表现是**焦点晚一帧到位**。对读屏用户，「点了按钮 → 新内容出现 → 焦点还在原地」这一帧是能被察觉的。

产品代码里**排查当时没有任何 `useLayoutEffect`**，焦点一律走被动 `useEffect`。（2026-12-08 起按 §7 方案 B 分批改为 `useLayoutEffect`。）

---

## 5. 另一类：App.settings 那条不是同族

```
× 手动添加落到当前配置，主界面节点数随之变化   1040ms
  TestingLibraryElementError: Unable to find role="button" and name "添加节点"
```

**1040ms 就是 `findByRole` 默认 1000ms 超时到点**，属于「等不够」，不是「断早了」。它只在 CPU 被榨干（我们额外塞满核心）时出现；真实环境点一下标签页几毫秒就更新完，1000ms 绰绰有余。**建议不动** —— 给它单独加超时只会掩盖「真的变慢了」。

---

## 6. 已做的改动（记录时均未提交）

```
 M src/components/MyServerTopUp.test.tsx          ← 焦点断言包 waitFor（§3.1 那条）
 M src/components/MyServerDetail.test.tsx         ← :899 包 waitFor；:1005 撤销误改
 M src/components/HelperPermissionDialog.test.tsx ← 包 waitFor + 更正注释理由
 M src/App.aiOptional.test.tsx                    ← 同上（同一个对话框）
 M src/App.shell.test.tsx                         ← ⚠️ 临时探针，**不要提交**
```

两条说明：

- **`:1005` 是撤销，不是新改**。那处聚焦其实是在 `catch` 里**同步**调用的（`MyServerDetail.tsx:247`），等 `readOnly === false` 成立时它早就落好了；包 `waitFor` 既无必要，又把「失败后必须立刻送回焦点」偷偷放宽成「1 秒内」，属修过头。
- `HelperPermissionDialog` / `App.aiOptional` 的注释里原先写了「与 findByRole 的轮询赛跑」这个机制 —— **该机制已被我们自己的实验证伪**（把 `osPlatform` 拖到 30ms 宏任务，旧写法照样通过），注释已改成事实陈述。

另：`bbfec23a` 提交里已经进了其中两处改动（作者 hopwesley），那条提交信息里还留着那句被证伪的机制说法。已发布的 main 不重写历史，以本文 §4 的更正为准——§4 更正的是「`act` 会同步冲刷被动 effect」这个前提；`findByRole` 只是把断言推后，不是根因。

**2026-12-08 复核**：这些改动都不以未提交形式存在。其中两处 `waitFor`（`App.aiOptional.test.tsx`、`HelperPermissionDialog.test.tsx`）已随 `bbfec23a` 进 main；另两处（`MyServerTopUp.test.tsx`、`MyServerDetail.test.tsx`）与 `App.shell` 探针从未进树，那两处至今仍是同步断言。方案 B 落地时按当前代码重做，不按 §6 这份清单。随着批 2b（`ef049fce`）回退 `waitFor`，`bbfec23a` 带进来的「与 findByRole 的轮询赛跑」注释也一并删除，当前树里已无。

## 7. 拍板结论（2026-12-08）

**① 根治方案：B（产品侧把聚焦从 `useEffect` 换成 `useLayoutEffect`）**

- 理由：焦点应和内容同一帧到位。被动 effect 留下的那段「界面已更新、焦点未落」不只是测试脆弱，读屏用户也察觉得到；B 把整个家族从根上消掉，A 只是把已知用例的断言放宽成「1 秒内」。
- **边界（重要）**：判据是**触发聚焦的那次提交里目标元素是否已渲染**——effect 体直接指向同一提交里已渲染的元素（ref 指向本次渲染的元素，或在其内部 querySelector 已渲染的节点），就转布局 effect。状态由异步回调推进不构成例外：只要推进会渲染出目标元素，聚焦就发生在同一次提交（`MyServerTopUp` 的 `waiting`/`paid`、`HelperPermissionDialog` 的 `platform` 都是这样）。只有目标 DOM/ref 要等后续提交、或由别的 effect/回调才填好（链式）时，才保持 `useEffect`。
- 与 trap 的约定：`useFocusTrap` 先声明，自有聚焦 effect 声明在它之后；同一提交里先落 trap 的首个可聚焦元素，再由自有 effect 覆盖。
- 处理函数里同步调用的 `focus()` 本来就不在 effect 里，不动。
- B 之后，测试侧为这一族加的 `waitFor` 可以回退，断言保持同步（不要放宽成「1 秒内」）。
- 实现分批派给主 App 开发会话，每批经 review 后由协调会话提交。

**② `App.shell.test.tsx` 临时探针：不进提交。** 需要时留本地排查，当前树里也没有它。

**③ `App.settings` 那条 1040ms：不动。** 是 `findByRole` 默认超时到点，属「等不够」；单独加超时只会掩盖真的变慢。

**落地状态（2026-12-08）**：批 1、2a、2b、3a–3d 全部完成并经交叉评审提交（`dd8713f5`、`1ca6c88e`、`ef049fce`、`6975e96c`、`51063cf3`、`88022ae4`、`caf8b5a0`）。主 App（`src/`）非测试文件 56 处 `.focus()` / 23 文件里，A 类（元素已挂载即聚焦）已全部改为布局 effect，剩余只有事件处理/回调与 `useFocusTrap` 内部；测试侧为这一族加的等待已全部回退为同步断言。`useFocusTrap` 的初始聚焦也改为布局 effect——声明在它之后的自有聚焦 effect 会覆盖它。每批自验与评审都跑 `tsc --noEmit`（批 3d 的 `ConnectionOverlay` 未用 import 是评审跑 tsc 才抓到的，vitest 不报）。可选、未做：`App.servers.test:1445/1449` 两处同步化清理（来自节点诊断功能 `dfdfc0a9`/`4febe720`，非本族补丁）。

---

## 附：复现命令

过度订阅（10 核机器上开 20 个 worker），家族成员约 40 轮出 2–3 次：

```bash
for i in $(seq 1 40); do
  npx vitest run --maxWorkers=20 > /tmp/run-$i.log 2>&1
  grep -E "^\s+×" /tmp/run-$i.log
done
```

给 CPU 加压（会先撞上 `App.settings` 那条超时，属另一类）：

```bash
yes > /dev/null & yes > /dev/null & yes > /dev/null &
for i in $(seq 1 10); do npx vitest run > /tmp/run-$i.log 2>&1; done
kill %1 %2 %3
```
