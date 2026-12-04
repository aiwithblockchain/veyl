import { useEffect, useRef, useState, type RefObject } from "react";

/**
 * WebView edge-to-edge 下 IME 占用的高度（px）。
 * innerHeight 不随键盘收缩，只能靠 visualViewport 计算；未弹出或无该 API 时为 0。
 */
export function useKeyboardInset(): number {
  const [inset, setInset] = useState(0);

  useEffect(() => {
    const viewport = window.visualViewport;
    if (!viewport) return;
    const update = () => {
      setInset(
        Math.max(
          0,
          window.innerHeight - viewport.height - viewport.offsetTop,
        ),
      );
    };
    update();
    viewport.addEventListener("resize", update);
    viewport.addEventListener("scroll", update);
    return () => {
      viewport.removeEventListener("resize", update);
      viewport.removeEventListener("scroll", update);
    };
  }, []);

  return inset;
}

/**
 * 键盘抬升量：键盘高度或目标元素的高度变化时重算。
 * 错误条 / 粘贴提示出现后面板会变高，只盯键盘高度会漏掉这种「本来放得下、
 * 后来放不下」的情况。compute 返回 0 表示不抬，返回正数表示要补的 padding。
 */
export function useKeyboardLift(
  target: RefObject<HTMLElement | null>,
  compute: (inset: number) => number,
): number {
  const inset = useKeyboardInset();
  const computeRef = useRef(compute);
  computeRef.current = compute;
  const [lift, setLift] = useState(0);

  useEffect(() => {
    const run = () => setLift(computeRef.current(inset));
    run();
    const element = target.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(run);
    observer.observe(element);
    return () => observer.disconnect();
  }, [inset, target]);

  return lift;
}
