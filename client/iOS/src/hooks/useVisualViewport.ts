import { useEffect } from "react";

/**
 * 把视觉视口尺寸写进 CSS 变量：iOS 键盘弹起时 app 高度跟着缩，
 * 底部按钮和弹层不会被顶到键盘下面，也不会整体错位。
 */
export function useVisualViewport() {
  useEffect(() => {
    const viewport = window.visualViewport;
    if (!viewport) return;

    let frame = 0;
    const apply = () => {
      frame = 0;
      document.documentElement.style.setProperty(
        "--vvh",
        `${viewport.height}px`,
      );
      document.documentElement.style.setProperty(
        "--vv-top",
        `${viewport.offsetTop}px`,
      );
    };
    const schedule = () => {
      if (frame) return;
      frame = window.requestAnimationFrame(apply);
    };

    apply();
    viewport.addEventListener("resize", schedule);
    viewport.addEventListener("scroll", schedule);

    return () => {
      if (frame) window.cancelAnimationFrame(frame);
      viewport.removeEventListener("resize", schedule);
      viewport.removeEventListener("scroll", schedule);
      document.documentElement.style.removeProperty("--vvh");
      document.documentElement.style.removeProperty("--vv-top");
    };
  }, []);
}
