# veyl-cli「编辑信息」实施计划

**目标：** 配置右键菜单在「重命名」与「删除」之间加一项「编辑信息」，让订阅链接失效的配置能在**原配置上就地换链接**——名称、接管方式、流量范围、创建时间保留，节点按新链接换新。

**架构：** 新增一条后端命令 `profile_edit_url(id, url)`：先解析链接、拉取、跑完装配与内核校验（全程不写本机），全部通过后才落盘（先写节点与元数据，最后写密钥）。前端复用导入弹层的形状，另起一个 `EditProfileDialog`。

**技术栈：** Rust（Tauri 2）+ React 19 + TypeScript，测试用 `cargo test` / `vitest`。

**Spec：** `docs/design/client-apps/design.md`（§2 数据模型、§7 失败路径、§10 关键不变量）与 `docs/design/client-apps/requirements.md`、`docs/design/client-apps/flows.md`。本计划同时修正 `flows.md` 里既有的「重新粘贴要新增一条」流程。

## 全局约束

- **界面与元数据永不出现完整链接或令牌**（design.md §10 不变量 #1）。输入框留空，只用主机名做上下文；`Display` / `Debug` / 错误文案一律打码。
- 文案中文，错误三段式「发生了什么 → 为什么 → 现在做什么」（`AppError` 的 message / reason / hint）。
- 界面改动限定在 `client/pc/`，文档改动限定在 `docs/`；不碰主客户端（仓库根的 `src/`）。
- 已连接时改动**下次连接生效**，不做运行中热替换——与既有「刷新」同一口径。
- 不 commit、不跑 release 构建、不启动 App（等评审通过后由用户决定）。

## Review Focus

1. 拉取最长 20 秒：期间点遮罩、按 Esc、再点一次「保存」都不能丢输入或重复提交。
2. 换令牌但主机不变（最常见的失效恢复）：指纹必须跟着换，否则新链接下次导入会被误判成「和已导入的那条重复」。
3. 改完链接后 `current_node` 可能指向新订阅里不存在的 tag：界面不能高亮一个不存在的节点。
4. 拉取的 20 秒窗口里用户改了名或删了这条配置：写回只覆盖节点与来源字段，不能把旧快照整份盖回去（与 `refresh` 同一处理），删除后要报「已经不存在」。
5. 保存失败后再点一次：必须幂等，不能留下「新节点配旧链接」还能继续操作的状态。

---

## Task 1：后端 `profile_edit_url`

**Files:**
- Modify: `client/pc/src-tauri/src/commands.rs`（`fetch_error` 的 401 hint、新增 `edit_url` 与 `profile_edit_url`、测试）
- Modify: `client/pc/src-tauri/src/lib.rs`（注册命令）
- Test: `client/pc/src-tauri/src/commands.rs` 的 `mod tests`

**Interfaces:**
- Produces: `pub async fn edit_url(state: &AppState, id: &str, raw_url: &str) -> AppResult<Profile>`；Tauri 命令 `profile_edit_url(app, state, id: String, url: String) -> AppResult<Profile>`，返回换链接后的 `Profile`。
- Consumes: `SubscriptionUrl::parse`、`fetch::fetch_profile`、`prepare`、`fetch_error`、`secret_set`、`store::{get,upsert,write_raw,write_runtime,remove_runtime,write_source_hash}`、`subscription_fingerprint`、`state.sync_lock`、`emit_profiles`。

- [ ] **Step 1：写失败测试**

在 `mod tests` 里加四条，沿用现成的 `serve` / `ok_json` / `status` / `url_for` 夹具：

```rust
/// 换链接：节点换新，名称 / 接管方式 / 流量范围 / 创建时间都留在原地。
#[tokio::test]
async fn editing_a_link_keeps_the_profile_and_swaps_the_nodes() { /* 见断言表 */ }

/// 新链接拉不通：本机一点没动。
#[tokio::test]
async fn editing_to_a_link_that_fails_keeps_everything_untouched() { /* ... */ }

/// 文件来源没有订阅链接可改。
#[tokio::test]
async fn editing_a_file_profile_is_rejected() { /* ... */ }

/// 链接形态不对，连请求都不该发。
#[tokio::test]
async fn editing_with_a_malformed_link_is_rejected() { /* ... */ }
```

三条的关键断言：

1. `editing_a_link_keeps_the_profile_and_swaps_the_nodes`
   - 服务器 A（`url_for(addr_a)`）回 `sample_config()`（含 `node-a`）；服务器 B（`url_for(addr_b)`，另一个端口 → 另一台主机）回一份含 `node-b` 的配置。
   - `import_url(A)` 后把这条改成用户的样子：`rename(&state, &id, "我的订阅")`，再用 `store.get` + 改 `connect_mode = SystemProxy` / `traffic_scope = Global` / `current_node = Some("node-a")` + `upsert` 存回去，记下 `created_at`。
   - `edit_url(&state, &id, &url_for(addr_b))` 成功后：`id`、`name`、`connect_mode`、`traffic_scope`、`created_at` 全不变；`source` 的 host 变成 `127.0.0.1:<addr_b.port()>`；`node_count == 1`；`sync_state == SyncState::Ok`；`sync_error.is_none()`；`current_node.is_none()`（`node-a` 不在新节点里）。
   - `read_raw(&id)` 含 `node-b` 不含 `node-a`。
   - `state.secrets.get(&id)` == `url_for(addr_b)`。
   - `find_duplicate_url(&state, &url_for(addr_b))` 返回这条 `id`；`find_duplicate_url(&state, &url_for(addr_a))` 返回 `None`（指纹跟着换了）。

2. `editing_to_a_link_that_fails_keeps_everything_untouched`
   - 服务器 A 回 200；服务器 B 一律回 `status("401 Unauthorized")`。
   - `import_url(A)` 后记下 `store.get(&id)`、`store.source_hash(&id)`、`read_raw(&id)`、`secrets.get(&id)`。
   - `edit_url(&state, &id, &url_for(addr_b)).await` 报错（`error.code == "UNAUTHORIZED"`）。
   - 上面记下的四项逐项不变；`sync_state` 仍是 `Ok`、`sync_error` 仍是 `None`。

3. `editing_a_file_profile_is_rejected`：`import_file` 一条后 `edit_url(&state, &id, &url_for(addr))` 报错，`error.message` 含「订阅」，且该配置的 `read_raw` 不变。

4. `editing_with_a_malformed_link_is_rejected`：`edit_url(&state, &id, "https://vpn.example.com/v1/mobile/profile")` 报错（`code == "INVALID_ARGUMENT"`），且没有发出请求（用 `AtomicUsize` 计数器钉住 handler 命中 0 次）。

- [ ] **Step 2：跑测试确认失败**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib commands::tests::editing -- --nocapture`
Expected: 编译失败——`edit_url` 未定义。

- [ ] **Step 3：改 `fetch_error` 的 401 hint 为中性**

`client/pc/src-tauri/src/commands.rs:237`：`"回主客户端复制新的链接，重新导入。"` → `"回主客户端重新生成并复制新链接。"`（这个 hint 现在会被导入与编辑两处共用，「重新导入」在编辑弹层里是错的；`with_reason` 已说明原因，不必重复）。

- [ ] **Step 4：实现 `edit_url`**

放在 `refresh` 之后、`mark_sync` 之前。骨架：

```rust
/// 就地换上一条新链接：先拉取校验，全程不写本机；通过后才落盘。
pub async fn edit_url(state: &AppState, id: &str, raw_url: &str) -> AppResult<Profile> {
    // 与 refresh 共用同一把锁：两条路径都会写 raw / runtime。
    let _serial = state.sync_lock.lock().await;
    let url = SubscriptionUrl::parse(raw_url)?;
    let current = state.store.get(id)?.ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    if matches!(current.source, ProfileSource::File { .. }) {
        return Err(AppError::invalid("文件导入的配置没有订阅链接").with_hint("本地文件要换内容就删掉重新导入一份。"));
    }

    let body = match fetch::fetch_profile(&state.http, &url).await {
        FetchOutcome::Ok(body) => body,
        other => return Err(fetch_error(other)),
    };
    let prepared = prepare(state, &body).await?;

    // 拉取期间用户可能改了名、改了接管方式，甚至删了这份配置：写之前以磁盘为准，
    // 只覆盖与来源和节点有关的字段（与 refresh 同一处理）。
    let Some(mut updated) = state.store.get(id)? else {
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    };
    let raw_text = serde_json::to_string(&prepared.raw).map_err(|error| AppError::internal(error.to_string()))?;
    state.store.write_raw(id, &raw_text)?;
    match &prepared.runtime {
        Some(runtime) => state.store.write_runtime(id, runtime)?,
        None => state.store.remove_runtime(id)?,
    }
    let tags: Vec<&str> = prepared.nodes.iter().map(|node| node.tag.as_str()).collect();
    if updated.current_node.as_deref().is_some_and(|tag| !tags.contains(&tag)) {
        updated.current_node = None;
    }
    updated.source = ProfileSource::Subscription { host: url.host() };
    updated.node_count = prepared.nodes.len();
    updated.last_synced_at = Some(now_millis());
    updated.sync_state = SyncState::Ok;
    updated.sync_error = None;
    updated.kernel_check = prepared.kernel;
    state.store.upsert(&updated)?;
    // 指纹只用来提示重复，写不进去不该把已经换好的链接判失败。
    if let Err(error) = state.store.write_source_hash(id, &subscription_fingerprint(&url)) {
        log::warn!("写入订阅指纹失败 code={}", error.code);
    }
    // 密钥最后写：它失败时配置停在「新节点 + 旧链接」，一次刷新就能看清真值；
    // 反过来会留下一条 sync_state 仍是 unauthorized 的配置，而那条不会再被自动刷新。
    secret_set(state.secrets.clone(), id, url.as_str()).await?;
    Ok(updated)
}
```

- [ ] **Step 5：加命令包装并注册**

```rust
/// 换上一条新链接。成功后这条配置的名称与连接偏好都留在原地。
#[tauri::command]
pub async fn profile_edit_url(app: AppHandle, state: State<'_, AppState>, id: String, url: String) -> AppResult<Profile> {
    let profile = match edit_url(state.inner(), &id, &url).await {
        Ok(profile) => profile,
        Err(error) => {
            log::warn!("编辑订阅链接失败 profile={id} code={}", error.code);
            return Err(error);
        }
    };
    log::info!("编辑订阅链接 profile={} nodes={}", profile.id, profile.node_count);
    emit_profiles(&app, state.inner());
    Ok(profile)
}
```

`lib.rs` 的 `invoke_handler` 里在 `commands::profile_rename` 旁加 `commands::profile_edit_url`。

注意日志里只出现 `profile.id` 与 `code`——链接与令牌不进日志。

- [ ] **Step 6：跑测试确认通过**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib commands::tests -- --nocapture`
Expected: 全绿（含既有的导入 / 刷新 / 查重用例）。

---

## Task 2：菜单项与编辑弹层

**Files:**
- Modify: `client/pc/src/api.ts`（`api.editUrl`）
- Modify: `client/pc/src/components/ProfileList.tsx`（菜单项 + `onEdit`）
- Create: `client/pc/src/components/EditProfileDialog.tsx`
- Modify: `client/pc/src/App.tsx`（状态与接线）
- Test: `client/pc/src/components/ProfileList.test.tsx`、`client/pc/src/components/EditProfileDialog.test.tsx`、`client/pc/src/App.test.tsx`

**Interfaces:**
- Consumes: Task 1 的命令 `profile_edit_url`。
- Produces: `EditProfileDialog` 的 props `{ profile: Profile; save: (id: string, url: string) => Promise<Profile>; findDuplicateUrl: (url: string) => Promise<Profile | null>; onSaved: (profile: Profile) => void; onClose: () => void }`；`ProfileList` 新增 prop `onEdit: (id: string) => void`。

样式复用现有的 `.overlay` / `.dialog` / `.dialog__title` / `.dialog__body` / `.field*` / `.btn*` / `.dialog__confirm*` / `.link`，**不改 `styles.css`**。

- [ ] **Step 1：写失败测试**

`ProfileList.test.tsx` 加两条：

```tsx
it("更多菜单里的编辑信息交给上层，位置在重命名与删除之间", () => {
  // 点「更多操作 配置一」→ 菜单里 role=menuitem 的文案顺序是 ["重命名", "编辑信息", "删除"]
  // 点「编辑信息」→ onEdit("p1") 被调用一次
});

it("本地文件没有编辑信息这一项", () => {
  // source.kind === "file" 时，菜单里只有 重命名 / 删除
});
```

新建 `EditProfileDialog.test.tsx`：

```tsx
it("提交把链接交给后端，成功后关不掉也不自己关", ...);   // save 收到 ("p1", 粘贴的链接)，随后 onSaved(profile)
it("链接为空时保存不可点", ...);                          // button[type=submit] disabled
it("命中另一条配置的同一个订阅时先问一句", ...);           // findDuplicateUrl 回别的 id → 出现确认块，此时 save 未被调用；
                                                        // 点「仍然保存」才调用 save
it("命中自己不算重复", ...);                              // findDuplicateUrl 回 p1 → 直接 save，没有确认块
it("后端报错时留在弹层里并显示三段式", ...);              // save reject → dialog 还在，出现 message，弹层未关
it("保存中不响应 Esc 与点遮罩", ...);                     // save 挂在 pending promise 上时 Esc/点遮罩都不触发 onClose
```

`App.test.tsx` 加一条：选中一条订阅配置的「编辑信息」后出现 `role=dialog` 的这个弹层。

- [ ] **Step 2：跑测试确认失败**

Run: `cd client/pc && npx vitest run src/components/ProfileList.test.tsx src/components/EditProfileDialog.test.tsx`
Expected: `EditProfileDialog` 模块不存在；菜单里没有「编辑信息」。

- [ ] **Step 3：`api.ts` 加一条命令**

```ts
/** 就地换上一条新链接：名称、接管方式与流量范围保留，节点按新链接更新。 */
editUrl: (id: string, url: string) => invoke<Profile>("profile_edit_url", { id, url }),
```

- [ ] **Step 4：`ProfileList` 加菜单项**

props 加 `onEdit: (id: string) => void`。在 `menuFor === profile.id` 的菜单里，「重命名」按钮之后插：

```tsx
{profile.source.kind === "subscription" ? (
  <button type="button" role="menuitem" className="profile-row__menu-item"
    onClick={() => { setMenuFor(null); onEdit(profile.id); }}>
    编辑信息
  </button>
) : null}
```

- [ ] **Step 5：写 `EditProfileDialog.tsx`**

照 `ImportDialog` 的形状（含它那套 Tab 焦点循环与遮罩点击），去掉文件导入与 `pending.kind`：

- props 见上；状态 `link`、`busy`、`error`、`pending: Profile | null`。
- 标题 `编辑配置信息`；正文：`这套配置的来源是 {host}。粘贴主客户端重新生成的链接，名称、接管方式与流量范围都会保留。`——`host` 取 `profile.source.kind === "subscription" ? profile.source.host : ""`；命中重复时正文换成 `这个链接和已经导入的《{pending.name}》是同一个订阅。`。
- 命中重复的确认块：`再保存一次，两条配置会各自刷新同一份订阅。` + `取消` / `仍然保存`；`aria-label={`确认重复链接 ${pending.name}`}`。
- 字段 `订阅链接`（`id="edit-subscription-link"`，`className="field__input num"`，`autoFocus`，`spellCheck={false}`，`autoComplete="off"`，placeholder 与导入一致 `https://veyl:…@主机/v1/mobile/profile`）。**不回填任何已有链接**。
- 提交：`link.trim() === ""` 直接返回；`findDuplicateUrl(link)` 命中且 `existing.id !== profile.id` → `setPending(existing)`；否则 `await save(profile.id, link)` → `onSaved(profile)`；`catch` → `setError(await toCommandError(failure))`。
- 按钮：`取消`（ghost，`disabled={busy}`）/ 提交 `保存`，busy 时文案 `保存中…` 且禁用。
- Esc 与点遮罩：`busy` 时无效；命中确认块时先退确认块再退弹层（照 `ImportDialog.dismiss`）。
- 错误用 `<ErrorNote error={error} />`。

- [ ] **Step 6：`App.tsx` 接线**

`const [editingId, setEditingId] = useState<string | null>(null);`
`const editing = editingId ? profiles.find((item) => item.id === editingId) ?? null : null;`

`ProfileList` 传 `onEdit={setEditingId}`；`onImported` 旁渲染：

```tsx
{editing ? (
  <EditProfileDialog
    profile={editing}
    save={api.editUrl}
    findDuplicateUrl={api.findDuplicateUrl}
    onSaved={(profile) => { setEditingId(null); void reload(profile.id); }}
    onClose={() => setEditingId(null)}
  />
) : null}
```

- [ ] **Step 7：跑测试与类型检查**

Run: `cd client/pc && npx vitest run && npx tsc --noEmit`
Expected: 全绿、无类型错误。

---

## Task 3：同步客户端设计文档

**Files:**
- Modify: `docs/design/client-apps/flows.md`（重新粘贴那条流程，与 401 表格行）
- Modify: `docs/design/client-apps/design.md`（§7 失败路径表的 401 行）
- Modify: `docs/design/client-apps/requirements.md`（§ 令牌轮换那条）
- Modify: `client/pc/docs/macos-verification.md`（真机走查表加一行）

- [ ] **Step 1：改 `flows.md:70`**

现在是「用户重新粘贴同一条链接：按正常导入新增一条新配置；旧配置需手动删除。」改成两条路径并列：配置的「编辑信息」就地换链接（名称、接管方式、流量范围与已选节点都留在原地，节点按新链接换新）；也可以照旧导入新链接再删旧的。401 那一行（`flows.md:112`）的「允许的动作」由「回桌面重新生成并导入」改成「回桌面重新生成，再在配置的『编辑信息』里换上」。

- [ ] **Step 2：改 `design.md` §7 表**

401 / 令牌轮换那行的「允许的动作」：`重新粘贴链接 / 删除配置` → `编辑信息换链接 / 删除配置`。

- [ ] **Step 3：改 `requirements.md`**

§「订阅拉取」失败处理那条（`requirements.md:45`）后面补一句：失效后不必新建配置——配置的「编辑信息」可以就地把链接换掉，名称与连接偏好保留。

- [ ] **Step 4：加真机走查行**

`client/pc/docs/macos-verification.md` 的表里加一行：粘贴一条 401 失效配置的新链接 → 左栏行恢复「已同步·时间」、名称与接管方式不变、节点列表换新；再粘贴一条错的链接 → 弹层里出现三段式错误，左栏那行仍停在「链接已失效」。

---

## 自验（评审前）

- [ ] `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib`
- [ ] `cd client/pc && npx vitest run && npx tsc --noEmit`
- [ ] 人工核对：`grep -rn "mp_\|/v1/mobile/profile" client/pc/src` 里没有把完整链接拼进界面的地方（placeholder 里的 `https://veyl:…` 是省略形，允许）。

## 不做的

- 文件来源的「编辑信息」（换内容就是删掉重新导入）。
- 已连接时的运行中热替换（与「刷新」同口径，下次连接生效）。
- 把旧链接回显到界面（违反不变量 #1）。

---

## 落地记录（2026-12-08）

三批都已写完并自验：`cargo test --lib` 273 通过、`npx vitest run` 104 通过、`npx tsc --noEmit` 无错。未提交。

### 与计划的一处偏离：落盘顺序反了

计划里写的是「先写节点与元数据、最后写密钥」，理由是密钥写失败会留下一条 `sync_state` 仍是 `unauthorized` 的配置、而那条不会再被自动刷新。评审指出这个理由只看到了**较罕见的**那种失败：系统钥匙串被拒才是最常见的失败，而在那个顺序下，配置会停在「节点已换新、链接还是旧的、状态却写着已同步」——一个**静默的谎**，要等下一轮自动刷新才翻回来（而 `autosync.rs` 只刷未失效的配置，所以还不一定翻得回来）。

改成**密钥先写**：存在性检查 → 来源检查 → 解析链接 → 拉取 → 装配与内核校验 → **重新读一次配置（拉取期间可能被删）** → 写密钥 → 写节点与元数据 → 写指纹。

- 密钥写失败（最常见）：什么都没动，报错即可。
- 密钥写成功而落盘失败（少见）：停在「新链接 + 旧节点」，报错看得见，再点一次保存或刷新就能前滚——重试是幂等的。
- 拉取期间被删：第二次读到 `None`，在写密钥**之前**就返回 `NOT_FOUND`，不留下一条没人认领的密钥。

配套：`profile_edit_url` 在**失败路径上也广播** `profiles-changed`，让界面永远照磁盘重读，不停在一份比磁盘更旧的说法上。

### 评审提出、已补的钉子

- 落盘阶段失败一条都没测（把 `secret_set` 挪走测试照样全绿）→ 新增 `editing_keeps_everything_in_place_when_the_secret_cannot_be_written`（可切换的密钥存储，导入后开始拒绝写入），逐项断言元数据、指纹、原文、密钥都没动。
- 拉取期间改名 / 删配置没有对应钉子（`refresh` 有）→ 新增 `an_edit_that_outlives_a_rename_keeps_the_new_name` 与 `an_edit_that_outlives_a_delete_does_not_bring_it_back`，沿用 `refresh` 那两个用例的 stall + channel 手法。
- `editing_a_file_profile_is_rejected` 没钉住「来源判断发生在请求之前」→ 加请求计数器。
- `SubscriptionUrl::parse` 原本排在存在性检查之前，配置已删 + 链接不合法会报 `INVALID_ARGUMENT` → 调整为存在性与来源检查在前。

未采纳（已确认可接受）：指纹写失败只记 warn、与 `import_url` 先例一致，属静默错位。

### 前端一批的评审

- 正文没说清保存的代价 → 补「保存后会按新链接重新拉取一次节点」（保存最长 20 秒，节点列表会被整份换掉，只承诺「名称保留」读起来像只改个地址）。
- 「不回显现有链接」的钉子偏弱（只断言输入框为空）→ 补 `dialog.textContent` 不含 `mp_`，才真钉住不变量 #1（不能用 `veyl:`：placeholder 的省略形里有）。
- **未采纳**：保存中输入框仍可编辑、而「取消」已禁用。与 `ImportDialog` 同形，两处不一致本身才是维护风险；20 秒窗口里用户接着打字、恰好保存成功导致这段输入被丢掉，这个坑导入也一样有，要改就两个一起改，不在这批里做。
- 核过没问题的：`busy` 期间 Esc / 遮罩 / 两个取消 / 提交 / Tab 都过闸；不置全局 `busy` 与导入一致（两条都由后端 `sync_lock` 串行）；保存期间配置被删会让弹层随 `editing` 变 null 消失，但模态挡掉了唯一的删除入口，单窗口走不到。

### 第三轮：整批端到端复核

前两轮都是批次内的，这一轮单独开了一个会话走端到端（菜单 → 命令 → 密钥与磁盘 → 界面回读）、文档一致性、跨层一致性、以及「别处有没有假设来源主机永不变」。**代码侧没发现问题**，三处都在文档里，已修：

1. `client/pc/docs/macos-verification.md` 的 A12 行被我粘在 A11 行尾（`） || A12`），渲染出来 A12 不是一行——全仓唯一记录「本功能真机未验」的地方，坏掉等于这条待复核项不存在。已拆成独立行。
2. `requirements.md` 把「失败」说满了：「拉取与装配全部通过才落盘，失败则旧链接与旧节点原样可用」。四类失败里前三类确实一点不写，但第四类（密钥已写、随后落盘失败）会停在「新链接 + 旧节点」——这正是本轮反顺序换来的性质。已限定成「拉取与校验的失败不落任何东西」，并补上第四类停在哪里、怎么前滚。
3. `design.md` 的 401 行把仍然可用的「重新导入」删掉了，与 `flows.md` 第 7 节新写的「照旧导入也行」口径不一致。已并列回去。

核过没问题的（评审给的原话）：成功链走通（弹层关 → `reload(id)` → 行恢复「已同步 · 时间」、详情换新）；「恢复正常自动刷新」成立（`autosync.rs` 每轮从 `store.list()` 现读 `sync_state`，不是缓存）；没有别处假设主机名不变（`ProfileSource` 在外只按种类匹配，`host` 只有 `source_label()` 与指纹两个消费者，`source_label` 前端根本没渲染）；不变量 #1 无新口子（`fetch.rs::network_message` 剥掉了可能含完整地址的 reqwest 错误）；已连接时改链接不会搞坏隧道；移动端确实没被波及；新测试名实相符。

### 真机未验

`client/pc/docs/macos-verification.md` 加了 A12 一条，标 `待复核`。Tauri 宿主不在浏览器预览里，界面行为目前只由 jsdom 用例覆盖（弹层提交 / 查重 / 失败留驻 / 保存中不关 / 不回显链接 / 菜单项只对订阅出现）。
