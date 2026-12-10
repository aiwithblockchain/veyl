(() => {
  const zh = (document.documentElement.lang || "").toLowerCase().startsWith("zh");
  const text = zh
    ? {
        preparing: "正在准备下载…",
        started: "下载已开始",
        failed: "下载暂时不可用，请稍后再试。",
      }
    : {
        preparing: "Preparing download…",
        started: "Download started",
        failed: "Download unavailable right now. Try again later.",
      };

  let hideTimer = 0;

  const live = document.createElement("div");
  live.className = "sr-only";
  live.setAttribute("role", "status");
  live.setAttribute("aria-live", "polite");
  document.body.appendChild(live);

  const toast = document.createElement("div");
  toast.className = "dl-toast";
  toast.hidden = true;
  document.body.appendChild(toast);

  function showToast(message, timeout) {
    live.textContent = "";
    requestAnimationFrame(() => { live.textContent = message; });
    toast.textContent = message;
    toast.hidden = false;
    clearTimeout(hideTimer);
    if (timeout) hideTimer = setTimeout(() => { toast.hidden = true; }, timeout);
  }

  async function startDownload(link) {
    const href = link.getAttribute("href");
    if (!href || link.dataset.downloadBusy === "1") return;
    link.dataset.downloadBusy = "1";
    link.classList.add("is-preparing");
    showToast(text.preparing, 0);

    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 15000);
    try {
      const res = await fetch(href, {
        method: "HEAD",
        cache: "no-store",
        signal: controller.signal,
      });
      if (!res.ok) throw new Error(String(res.status));
      showToast(text.started, 4000);
      window.location.assign(href);
    } catch {
      showToast(text.failed, 8000);
    } finally {
      clearTimeout(timeout);
      link.classList.remove("is-preparing");
      delete link.dataset.downloadBusy;
    }
  }

  document.addEventListener("click", (event) => {
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    ) {
      return;
    }
    const link = event.target instanceof Element ? event.target.closest('a[href*="/dl/"]') : null;
    if (!link) return;
    event.preventDefault();
    startDownload(link);
  });
})();
