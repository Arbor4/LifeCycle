import { useEffect, useLayoutEffect, useRef, useState } from "react";

const INITIAL_DELAY = 120; // ms: 比 macOS 原生 title (~900ms) 快 7 倍以上
const WARM_DELAY = 25;     // ms: 连续滑过相邻图标按钮时几乎瞬间切换
const WARM_WINDOW = 360;   // ms: 离开上一个按钮后保持热态的时间窗口
const GAP = 8;

function extractTip(el) {
  const nativeTitle = el.getAttribute("title");
  if (nativeTitle != null && nativeTitle.trim() !== "") {
    el.setAttribute("data-tip", nativeTitle);
    el.removeAttribute("title");
    return nativeTitle;
  }
  const saved = el.getAttribute("data-tip");
  return saved && saved.trim() !== "" ? saved : null;
}

function findTipTarget(node) {
  let el = node instanceof Element ? node : null;
  while (el && el !== document.body) {
    if (el.hasAttribute("title") || el.hasAttribute("data-tip")) {
      return el;
    }
    el = el.parentElement;
  }
  return null;
}

function getPreferredPos(el) {
  let cur = el;
  while (cur && cur !== document.body) {
    const pos = cur.getAttribute("data-tip-pos");
    if (pos) return pos;
    cur = cur.parentElement;
  }
  return "auto";
}

export default function TooltipHost() {
  const [tip, setTip] = useState(null); // { text, x, y, placement }
  const tipRef = useRef(null);
  const stateRef = useRef({
    target: null,
    timer: null,
    lastHideAt: 0,
    observer: null,
  });

  useEffect(() => {
    const st = stateRef.current;

    function clearTimer() {
      if (st.timer) {
        clearTimeout(st.timer);
        st.timer = null;
      }
    }

    function stopObserver() {
      if (st.observer) {
        st.observer.disconnect();
        st.observer = null;
      }
    }

    function hide(markWarm = true) {
      clearTimer();
      stopObserver();
      if (st.target && markWarm) {
        st.lastHideAt = Date.now();
      }
      st.target = null;
      setTip(null);
    }

    function computeCoords(el, text) {
      const r = el.getBoundingClientRect();
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const pref = getPreferredPos(el);

      if (pref === "right") {
        return {
          text,
          x: Math.min(vw - 12, r.right + GAP),
          y: Math.max(12, Math.min(vh - 12, r.top + r.height / 2)),
          placement: "right",
        };
      }
      if (pref === "bottom" || r.top < 46) {
        return {
          text,
          x: Math.max(12, Math.min(vw - 12, r.left + r.width / 2)),
          y: Math.min(vh - 12, r.bottom + GAP),
          placement: "bottom",
        };
      }
      return {
        text,
        x: Math.max(12, Math.min(vw - 12, r.left + r.width / 2)),
        y: Math.max(12, r.top - GAP),
        placement: "top",
      };
    }

    function showFor(el) {
      const text = extractTip(el);
      if (!text) return;
      clearTimer();
      stopObserver();
      st.target = el;

      // 监听动态 title 更新（例如「取消打包 (12s)」每秒变化）
      const obs = new MutationObserver(() => {
        if (st.target !== el) return;
        const fresh = extractTip(el);
        if (fresh) {
          setTip((prev) => (prev ? { ...prev, text: fresh } : prev));
        }
      });
      obs.observe(el, { attributes: true, attributeFilter: ["title", "data-tip"] });
      st.observer = obs;

      const warm = Date.now() - st.lastHideAt < WARM_WINDOW;
      const delay = warm ? WARM_DELAY : INITIAL_DELAY;
      st.timer = setTimeout(() => {
        if (st.target !== el || !document.contains(el)) return;
        const latest = extractTip(el);
        if (!latest) return;
        setTip(computeCoords(el, latest));
      }, delay);
    }

    function onMouseOver(e) {
      const target = findTipTarget(e.target);
      if (!target) {
        if (st.target) hide(true);
        return;
      }
      if (target === st.target) return;
      showFor(target);
    }

    function onMouseOut(e) {
      if (!st.target) return;
      const related = e.relatedTarget;
      if (related && st.target.contains(related)) return;
      const nextTarget = findTipTarget(related);
      if (nextTarget === st.target) return;
      hide(true);
    }

    function onDismiss() {
      hide(false);
    }

    document.addEventListener("mouseover", onMouseOver, true);
    document.addEventListener("mouseout", onMouseOut, true);
    document.addEventListener("mousedown", onDismiss, true);
    document.addEventListener("scroll", onDismiss, true);
    window.addEventListener("blur", onDismiss);
    document.addEventListener("keydown", onDismiss, true);

    return () => {
      clearTimer();
      stopObserver();
      document.removeEventListener("mouseover", onMouseOver, true);
      document.removeEventListener("mouseout", onMouseOut, true);
      document.removeEventListener("mousedown", onDismiss, true);
      document.removeEventListener("scroll", onDismiss, true);
      window.removeEventListener("blur", onDismiss);
      document.removeEventListener("keydown", onDismiss, true);
    };
  }, []);

  // 防止气泡溢出左右屏幕边界（布局前修正，无闪烁）
  useLayoutEffect(() => {
    const el = tipRef.current;
    if (!el || !tip) return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    if (tip.placement === "top" || tip.placement === "bottom") {
      if (rect.left < pad) {
        el.style.transform = `translate(${pad - rect.left - rect.width / 2}px, ${tip.placement === "top" ? "-100%" : "0"})`;
      } else if (rect.right > window.innerWidth - pad) {
        el.style.transform = `translate(${window.innerWidth - pad - rect.right - rect.width / 2}px, ${tip.placement === "top" ? "-100%" : "0"})`;
      }
    }
  }, [tip]);

  if (!tip) return null;

  const transform =
    tip.placement === "right"
      ? "translate(0, -50%)"
      : tip.placement === "bottom"
        ? "translate(-50%, 0)"
        : "translate(-50%, -100%)";

  return (
    <div
      ref={tipRef}
      role="tooltip"
      className="pointer-events-none fixed z-[9999] max-w-[300px] rounded-md border border-[var(--line3)] bg-[var(--bg2)] px-2.5 py-1 text-[12px] font-medium leading-4 text-[var(--txt)] shadow-lg"
      style={{
        left: `${tip.x}px`,
        top: `${tip.y}px`,
        transform,
        animation: "tip-in 90ms ease-out",
      }}
    >
      {tip.text}
    </div>
  );
}
