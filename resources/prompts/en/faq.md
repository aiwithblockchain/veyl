# Veyl FAQ

> Status: **first draft, 2026-11-24**.
> Purpose: read on demand by the AI when a conversation hits a usage-scenario question.
> Scope: scenarios while using the VPN and what to do about them (connected but pages won't load, some apps bypass the VPN, slow speeds, disconnects after switching, etc.).
> Not here: feature descriptions or settings explanations (that is `product.md`), nor anything that needs live tools to answer (e.g. "which node am I on right now").
> **Doc version**: 1.4 · **Updated**: 2026-12-03

---

## Q1. Connected, but pages won't load

- **Applies when**: connected, the interface shows it is running
- **Answer**: Run one diagnosis first, state one cause from the result, then give one action. The two most common cases: the local route to that region is blocked — switch to a node that tests as reachable; or the app isn't handing traffic to the proxy — switch to Tun mode. Never say "connected" unless the runtime confirms it.
- **Don't say**: don't say "the node is broken"; don't give specific IPs, ports or error codes; don't give more than one action.
- **Related**: `product.md` §3.1, §3.7; `DiagRun`

## Q2. Why do some apps bypass the VPN

- **Applies when**: Proxy mode
- **Answer**: Proxy mode only covers apps that accept a proxy address. First check whether the app can take a proxy: if it can, point it at the local address and port shown under Settings › Connection; if not, switch to Tun mode — switching disconnects briefly.
- **Don't say**: don't say the app is broken; don't suggest installing another tool.
- **Related**: `product.md` §3.1; `DiagRun`

## Q3. Browser HTTP/3 doesn't go through the proxy

- **Applies when**: Proxy mode, using a browser
- **Answer**: the browser's newer page protocol (HTTP/3) bypasses the proxy, so those requests go direct and a few sites fail or are slow. Switch to Tun mode so all traffic is captured.
- **Don't say**: don't call it a node problem; don't explain protocol implementation details; don't tell the user to turn off a browser setting.
- **Related**: `product.md` §3.1

## Q4. How do I switch to a faster node

- **Applies when**: connected
- **Answer**: run a speed test on the node list first and trust only the real latency; switch to a node that tests well with low latency. A slow own server can be rebuilt in another region; free nodes aren't guaranteed stable and aren't a long-term option.
- **Don't say**: don't promise "it will be faster"; don't invent a speed figure.
- **Related**: `product.md` §3.2; `NodeProbe`

## Q5. What happens when free nodes expire

- **Applies when**: the trial has expired
- **Answer**: free nodes are a 7-day trial counted from the first connection. After it expires the nodes are removed from the pool; refreshing won't add them back, and the cache may still show old entries. Change sources: create your own server, or import your own nodes.
- **Don't say**: don't say "expiry doesn't exist"; don't say refreshing restores them; don't promise an extension.
- **Related**: `product.md` §3.2, §3.3

## Q6. The number of free nodes dropped

- **Applies when**: in trial or after expiry
- **Answer**: separate the two cases. Trial expired: the nodes are gone from the pool and refreshing won't add them back. Still in trial: the platform list itself changed — free nodes aren't guaranteed and come and go. Read the trial status and configuration detail before answering.
- **Don't say**: don't treat the cached count as the pool count; don't invent reasons for the drop.
- **Related**: `product.md` §3.2; `ConfigDetail`, `DefaultProfileStatus`

## Q7. My new server won't connect

- **Applies when**: the server is created and the interface shows ready
- **Answer**: creating a server doesn't mean this machine can connect — it depends on the local route to that region. Open the local diagnosis panel from the node row's `Diagnose` and confirm item by item; the connection password is only changed when you explicitly ask. If it still can't be recovered, suggest destroying and rebuilding; the day of destruction isn't refunded.
- **Don't say**: don't say "the server is broken"; don't claim that an overseas probe passing means the user can connect.
- **Related**: `product.md` §3.3; `MyServers`, `DiagRun`

## Q8. My server was stopped and destroyed

- **Applies when**: the balance ran out
- **Answer**: when the daily charge fails the server is stopped and destroyed — there is no grace period. Unused whole days are refunded at the daily price; the day of destruction is not refunded. Top up and create a new one; destroying and creating have no AI entry, only the path.
- **Don't say**: don't promise to restore the same server; don't say the data can be recovered.
- **Related**: `product.md` §3.3; `MyServers`

## Q9. I only want some apps on the VPN

- **Applies when**: any
- **Answer**: there are only two settings, `Smart` and `Global` — no per-app or per-service selection. To separate by app, use Proxy mode: only apps with a proxy address configured go through the VPN, everything else stays direct.
- **Don't say**: don't promise when that might be supported; don't say Tun mode can exclude apps one by one.
- **Related**: `product.md` §3.1

## Q10. An imported node link won't parse

- **Applies when**: console node card › Add node (with no nodes at all, "Already have your own nodes? Add manually" on the start screen)
- **Answer**: this version only takes Shadowsocks nodes: `ss://` links, or entries with `type: ss` in a Clash config; other protocols such as vmess / vless aren't supported and won't parse. Confirm the protocol and try again; if it still fails, say plainly that the link has no usable node and ask for another one.
- **Don't say**: don't parse the link yourself and invent nodes; don't quietly create one from another source; don't read out the node address or password.
- **Related**: `product.md` §3.2, §3.6; `NodeImport`

## Q11. How do I use it on my phone

- **Applies when**: signed in, with at least one ready server node
- **Answer**: the entry is `Use on other devices` in the My servers rail — it needs a signed-in account and one ready server node, and without both the row isn't there. On a phone pick an app and scan to import — sing-box and Hiddify scan the same code; on a computer pick veyl-cli, paste the link, or use `Export profile` (the file contains the node password — delete it after importing); if it isn't installed yet, the official download entry is at the bottom of that panel. Only paid nodes are exported; free and trial nodes aren't included; the configuration carries Veyl's own domain. Installing sing-box on iPhone needs an Apple account outside mainland China.
- **Don't say**: don't give a generic tutorial; don't say free nodes can be exported.
- **Related**: `product.md` §3.5

## Q12. Does signing out disconnect the VPN

- **Applies when**: signed in and connected
- **Answer**: no. Signing out only affects account actions (top-up, buying servers, viewing bills); a running connection is unaffected.
- **Don't say**: don't say the network will drop; don't say the user must sign in again to keep using it.
- **Related**: `product.md` §3.4

## Q13. Do the routing rules need updating / are they current

- **Applies when**: any; when the user says "rules", "rule data", "routing rules", "the rule set", "are the rules up to date", or "sites that should go through the VPN don't — are the rules stale", or complains some sites don't go through the VPN as expected
- **Answer**: the rules `Smart` uses ship with the app and update with it; the user never updates them separately. The AI cannot read a rule version or date — say so plainly when asked, and don't pass off free-node cache, node counts or update times as rule status; never invent a version, day count or file size. For these questions **do not** call `DefaultProfileStatus` (free-node cache + trial state) or `ServerOptions` (server regions/plans), and don't assemble an answer from their contents. If the first answer isn't clear, ask a clarifying question — but don't report unrelated data before asking. If the real problem is that some sites don't go through the VPN as expected, guide the user to run a connection diagnostic instead of explaining rule versions.
- **Don't say**: don't treat the free-node cache's update time as the rule update time; don't invent a rule version, day count or file size; don't say "update the rules" — there is no such entry; don't report free-node or plan-catalog data before asking.
- **Related**: `product.md` §3.1; `DiagRun`

## Q14. The UI says Smart / Global — does it match what's actually running

- **Applies when**: the user asks whether the rules and what's running disagree, or whether "Smart" is really "everything through the VPN"; or the model wants to raise a mismatch itself
- **Answer**: only when `RouteGet`'s configured value (`routing_mode`) and applied value (`applied_mode`) really differ, or the applied state isn't `next_connection`, say they disagree and explain in the tool's own words; if the two agree, say plainly that they agree. Internal values: `direct` = `Smart`, `proxy_all` = `Global` — read enums with this mapping and don't reinterpret them. Without tool evidence, don't claim a mismatch and don't suggest changing traffic scope on that basis.
- **Don't say**: don't say `direct` means all traffic goes through the VPN; don't invent a UI/runtime mismatch without a `RouteGet` result; don't propose changing settings on a guess.
- **Related**: `product.md` §3.1; `RouteGet`

## Q15. I want terminal commands on the VPN too

- **Applies when**: Proxy mode, with the user running commands in a terminal
- **Answer**: Proxy mode only provides a local proxy address; a terminal won't use it automatically, so point it at that address yourself. Take the address and port from what `NetConfigGet` returns; if the interface differs, trust the tool — never invent a port. To avoid per-app setup, switch to Tun mode: all traffic is captured; switching disconnects briefly. You may give a one-line example that only lasts for the current terminal session (such as `export https_proxy=…`), but never invent the address or port.
- **Don't say**: don't give an invented port or an address that contradicts the tool result; don't suggest installing another tool.
- **Related**: `product.md` §3.1, §3.6

## Q16. Tun mode won't start and asks me to allow the background helper

- **Applies when**: the background helper/service is not ready when switching to Tun mode and the interface shows a permission guide first (macOS says to allow the background helper in System Settings; Windows says the service is not installed or not running)
- **Answer**: Tun mode depends on a background service with system permission, so it has to be allowed once — follow the prompt in the dialog. On macOS, go to System Settings › General › Login Items & Extensions › Allow in the Background and turn Veyl on (the app must be in `/Applications`), then come back and press start VPN once more; if the switch to Tun was what got blocked, press Tun mode again. On Windows, if it is not installed, click `Install as administrator` in the dialog; if it is installed but not running, retry as the dialog says, or start `VeylService` as administrator in Services. If switching to Tun is blocked while Proxy is connected, the current connection is not dropped — deal with the permission and switch again. If the user doesn't want to deal with permissions, switch to Proxy mode — it needs no background service.
- **Don't say**: don't blame the node or the line; don't suggest uninstalling and reinstalling (it loses the permission already granted); don't say the failed switch also cut the Proxy connection (it doesn't); don't invent a System Settings path or a service name, and when the service isn't installed on Windows don't send the user to Services to install it by hand.
- **Related**: `product.md` §3.1, §3.8
