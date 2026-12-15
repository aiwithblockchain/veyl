import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import {
  RAIL_MIN,
  clampWidth,
  railMaxFor,
  readRailPref,
  resolveRailWidth,
  writeRailWidth,
} from "./paneLayout";

const KEY_STEP = 16;
const KEY_STEP_FAST = 64;

interface DragState {
  startX: number;
  startWidth: number;
  value: number;
  pointerId: number;
}

function readInitialPref(): number | null {
  if (typeof localStorage === "undefined") return null;
  return readRailPref(localStorage);
}

/** 视口宽度：拖动上限随窗口走，窗口缩窄时要能把左栏压回去。 */
export function useViewportWidth(): number {
  const [width, setWidth] = useState(() =>
    typeof window === "undefined" ? 0 : window.innerWidth,
  );
  useEffect(() => {
    const onResize = () => setWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  return width;
}

/** 左栏拖拽：宽度偏好持久化，实际宽度由窗口算出。 */
export function useRailWidth(windowWidth: number) {
  const [pref, setPref] = useState<number | null>(readInitialPref);
  const [drag, setDrag] = useState<number | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const rafRef = useRef<number | null>(null);

  const layout = resolveRailWidth(windowWidth, pref);
  const rail = drag ?? layout.rail;
  const railMax = railMaxFor(windowWidth);

  const cancelDrag = useCallback(() => {
    dragRef.current = null;
    setDrag(null);
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
  }, []);

  const commit = useCallback((value: number) => {
    setPref(Math.round(value));
    if (typeof localStorage !== "undefined") {
      writeRailWidth(localStorage, value);
    }
  }, []);

  // 窗口变化时旧边界不再成立，直接取消这次拖拽，由布局重算接管。
  useEffect(() => {
    if (dragRef.current) cancelDrag();
  }, [windowWidth, cancelDrag]);

  useEffect(() => {
    if (drag === null) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      cancelDrag();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [drag, cancelDrag]);

  useEffect(() => {
    if (drag === null) return;
    document.body.dataset.resizing = "true";
    return () => {
      delete document.body.dataset.resizing;
    };
  }, [drag]);

  useEffect(
    () => () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      delete document.body.dataset.resizing;
    },
    [],
  );

  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      startX: event.clientX,
      startWidth: rail,
      value: rail,
      pointerId: event.pointerId,
    };
    setDrag(rail);
  };

  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = dragRef.current;
    if (!current) return;
    const raw = current.startWidth + (event.clientX - current.startX);
    current.value = clampWidth(raw, RAIL_MIN, railMax);

    // 一帧只提一次，pointermove 密的时候不把 React 更新打成连发。
    if (rafRef.current === null) {
      rafRef.current = requestAnimationFrame(() => {
        rafRef.current = null;
        const now = dragRef.current;
        if (now) setDrag(now.value);
      });
    }
  };

  const finishDrag =
    (persist: boolean) => (event: ReactPointerEvent<HTMLDivElement>) => {
      const current = dragRef.current;
      if (!current) return;
      try {
        if (event.currentTarget.hasPointerCapture(current.pointerId)) {
          event.currentTarget.releasePointerCapture(current.pointerId);
        }
      } catch {
        // 指针已经释放时忽略。
      }
      // 没移动就不写偏好：单击手柄不该改变宽度记忆。
      if (persist && current.value !== current.startWidth) {
        commit(current.value);
      }
      cancelDrag();
    };

  const adjust = (value: number) => commit(clampWidth(value, RAIL_MIN, railMax));

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    // ARIA Window Splitter 惯例：Home = 最小，End = 最大；复位走双击。
    if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      adjust(event.key === "Home" ? RAIL_MIN : railMax);
      return;
    }
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const step = event.shiftKey ? KEY_STEP_FAST : KEY_STEP;
    const delta = event.key === "ArrowRight" ? step : -step;
    if ((delta > 0 && rail >= railMax) || (delta < 0 && rail <= RAIL_MIN)) return;
    adjust(rail + delta);
  };

  const onDoubleClick = () => adjust(resolveRailWidth(windowWidth, null).rail);

  return {
    rail,
    railMax,
    dragging: drag !== null,
    handleProps: {
      onPointerDown,
      onPointerMove,
      onPointerUp: finishDrag(true),
      onPointerCancel: finishDrag(false),
      onLostPointerCapture: finishDrag(true),
      onKeyDown,
      onDoubleClick,
    },
  };
}
