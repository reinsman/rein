import { useEffect, useId, useRef, useState } from "react";
import codex from "../console/public/providers/codex.svg?inline";
import pi from "../console/public/providers/pi.svg?inline";
import antigravity from "../console/public/providers/antigravity.svg?inline";
import deepseek from "./marks/deepseek-color.svg?inline";

// Exact macOS-Dock magnification constants from Hub
const BASE_ICON_SIZE = 34;
const MAX_ICON_SIZE = 48;
const ICON_GAP = 10;
const STRIDE = BASE_ICON_SIZE + ICON_GAP;
const GAUSSIAN_SIGMA = 32;
const RAMP_IN_SPEED = 22.0;
const RAMP_OUT_SPEED = 16.0;

// Exact Dual Semi-Arc SVG Geometry from AgentRingIcon.tsx
const VIEWBOX_SIZE = 36;
const CENTER = VIEWBOX_SIZE / 2;
const RING_RADIUS = 16.2;
const GAP_HALF_DEG = 10;
const GAP_HALF_RAD = (GAP_HALF_DEG * Math.PI) / 180;
const ARC_SPAN_DEG = 180 - GAP_HALF_DEG * 2;
const HALF_ARC_LENGTH = RING_RADIUS * ((ARC_SPAN_DEG * Math.PI) / 180);

const ARC_DX = RING_RADIUS * Math.sin(GAP_HALF_RAD);
const ARC_DY = RING_RADIUS * Math.cos(GAP_HALF_RAD);
const f = (n) => n.toFixed(3);

// Left semi-arc (5h short-term): 6 o'clock -> clockwise via 9 o'clock -> 12 o'clock
const LEFT_ARC_D = `M ${f(CENTER - ARC_DX)} ${f(CENTER + ARC_DY)} A ${RING_RADIUS} ${RING_RADIUS} 0 0 1 ${f(CENTER - ARC_DX)} ${f(CENTER - ARC_DY)}`;
// Right semi-arc (7d weekly): 6 o'clock -> counter-clockwise via 3 o'clock -> 12 o'clock
const RIGHT_ARC_D = `M ${f(CENTER + ARC_DX)} ${f(CENTER + ARC_DY)} A ${RING_RADIUS} ${RING_RADIUS} 0 0 0 ${f(CENTER + ARC_DX)} ${f(CENTER - ARC_DY)}`;

const HUB_AGENTS = [
  {
    id: "codex",
    name: "Codex",
    src: codex,
    invertDark: true,
    color: "#7E8FA6",
    status: "running",
    left5h: 78,
    right7d: 64,
    anim: "hub-anim-bob",
  },
  {
    id: "pi",
    name: "Pi",
    src: pi,
    invertDark: false,
    color: "#F1BE58",
    status: "idle",
    left5h: 92,
    right7d: 85,
    anim: "",
  },
  {
    id: "antigravity",
    name: "Antigravity",
    src: antigravity,
    invertDark: false,
    color: "#00B95C",
    status: "waiting",
    left5h: 68,
    right7d: 74,
    anim: "hub-anim-float",
  },
  {
    id: "deepseek",
    name: "DeepSeek",
    src: deepseek,
    invertDark: false,
    color: "#4D6BFE",
    status: "error",
    left5h: 54,
    right7d: 82,
    anim: "hub-anim-error-sos",
  },
];

const STATUS_LABEL = {
  running: { zh: "工作中", en: "Running" },
  waiting: { zh: "需要交互", en: "Needs input" },
  error: { zh: "执行异常", en: "Error" },
  idle: { zh: "空闲中", en: "Idle" },
};

function hexToRgba(hex, alpha) {
  const raw = (hex || "#4ADE80").replace("#", "").trim();
  const r = parseInt(raw.slice(0, 2), 16);
  const g = parseInt(raw.slice(2, 4), 16);
  const b = parseInt(raw.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function HubAgentRing({
  agent,
  cn,
  isHovered,
  dimmed,
  receiveKey = 0,
  slotRef,
  imgRef,
}) {
  const uid = useId().replace(/:/g, "");
  const sheenMaskId = `hub-sheen-mask-${uid}`;
  const sheenGradId = `hub-sheen-grad-${uid}`;
  const isRunning = agent.status === "running";
  const isWaiting = agent.status === "waiting";
  const isError = agent.status === "error";
  const leftOffset = HALF_ARC_LENGTH * (1 - agent.left5h / 100);
  const rightOffset = HALF_ARC_LENGTH * (1 - agent.right7d / 100);
  const statusText = STATUS_LABEL[agent.status]?.[cn ? "zh" : "en"] ?? "";

  return (
    <div
      className={
        "topHubItem" + (dimmed ? " is-dimmed" : "") + (isHovered ? " is-hovered" : "")
      }
    >
      <div ref={slotRef} data-hub-slot={agent.id} className="topHubSlot">
        {/* Running, Waiting & Error: Brand-colored luminous breathing aura */}
        {(isRunning || isWaiting || isError) && (
          <span
            className="topHubAura hub-anim-work-aura"
            style={{
              background: `radial-gradient(circle, ${hexToRgba(agent.color, 0.56)} 0%, ${hexToRgba(agent.color, 0)} 72%)`,
            }}
          />
        )}

        {/* Waiting (awaiting interaction): Expanding outward halo ring */}
        {isWaiting && (
          <span
            className="topHubWaitRing hub-anim-wait-ring"
            style={{
              borderColor: agent.color,
              boxShadow: `0 0 10px ${hexToRgba(agent.color, 0.78)}`,
            }}
          />
        )}

        {/* Soft radial ambient tint behind the icon */}
        <span
          className="topHubBackdrop"
          style={{
            background: `radial-gradient(circle, ${hexToRgba(
              agent.color,
              isRunning ? 0.32 : isHovered ? 0.26 : 0.16,
            )} 0%, ${hexToRgba(agent.color, 0)} 76%)`,
          }}
        />

        {/* Dual Semi-Arc Subscription Progress Gauge (Left = 5h, Right = 7d) */}
        <svg
          className="topHubGauge"
          viewBox={`0 0 ${VIEWBOX_SIZE} ${VIEWBOX_SIZE}`}
          style={{
            filter:
              isRunning || isWaiting || isError
                ? `drop-shadow(0 0 4px ${hexToRgba(agent.color, 0.78)})`
                : undefined,
          }}
        >
          <path
            d={LEFT_ARC_D}
            fill="none"
            stroke="rgba(255,255,255,0.16)"
            strokeWidth="2.1"
            strokeLinecap="round"
            style={{ opacity: 0.78 }}
          />
          <path
            d={RIGHT_ARC_D}
            fill="none"
            stroke="rgba(255,255,255,0.16)"
            strokeWidth="2.1"
            strokeLinecap="round"
            style={{ opacity: 0.78 }}
          />
          <path
            d={LEFT_ARC_D}
            fill="none"
            stroke={agent.color}
            strokeWidth="2.5"
            strokeLinecap="round"
            strokeDasharray={HALF_ARC_LENGTH}
            strokeDashoffset={leftOffset}
          />
          <path
            d={RIGHT_ARC_D}
            fill="none"
            stroke={agent.color}
            strokeWidth="2.5"
            strokeLinecap="round"
            strokeDasharray={HALF_ARC_LENGTH}
            strokeDashoffset={rightOffset}
            style={{ opacity: 0.82 }}
          />

          {/* Running: 360° orbiting soft luminous sheen masked strictly onto the dual semi-arcs */}
          {isRunning && (
            <>
              <defs>
                <linearGradient id={sheenGradId} x1="0" y1="0" x2="1" y2="0">
                  <stop offset="12%" stopColor="#FFFFFF" stopOpacity="0" />
                  <stop offset="32%" stopColor="#FFFFFF" stopOpacity="0.24" />
                  <stop offset="50%" stopColor="#FFFFFF" stopOpacity="0.98" />
                  <stop offset="68%" stopColor="#FFFFFF" stopOpacity="0.24" />
                  <stop offset="88%" stopColor="#FFFFFF" stopOpacity="0" />
                </linearGradient>
                <mask
                  id={sheenMaskId}
                  maskUnits="userSpaceOnUse"
                  x="0"
                  y="0"
                  width={VIEWBOX_SIZE}
                  height={VIEWBOX_SIZE}
                >
                  <path
                    d={LEFT_ARC_D}
                    fill="none"
                    stroke="#FFFFFF"
                    strokeOpacity="0.32"
                    strokeWidth="2.6"
                    strokeLinecap="round"
                  />
                  <path
                    d={RIGHT_ARC_D}
                    fill="none"
                    stroke="#FFFFFF"
                    strokeOpacity="0.32"
                    strokeWidth="2.6"
                    strokeLinecap="round"
                  />
                  <path
                    d={LEFT_ARC_D}
                    fill="none"
                    stroke="#FFFFFF"
                    strokeWidth="2.6"
                    strokeLinecap="round"
                    strokeDasharray={HALF_ARC_LENGTH}
                    strokeDashoffset={leftOffset}
                  />
                  <path
                    d={RIGHT_ARC_D}
                    fill="none"
                    stroke="#FFFFFF"
                    strokeWidth="2.6"
                    strokeLinecap="round"
                    strokeDasharray={HALF_ARC_LENGTH}
                    strokeDashoffset={rightOffset}
                  />
                </mask>
              </defs>
              <g mask={`url(#${sheenMaskId})`}>
                <rect
                  x="0"
                  y="0"
                  width={VIEWBOX_SIZE}
                  height={CENTER}
                  fill={`url(#${sheenGradId})`}
                  className="hub-anim-ring-sheen"
                />
              </g>
            </>
          )}
        </svg>

        {/* Receive Ripple Wave on Paper Plane Arrival */}
        {receiveKey > 0 && (
          <span
            key={`ripple-${receiveKey}`}
            className="topHubRipple hub-anim-ripple"
            style={{ borderColor: agent.color }}
          />
        )}

        {/* Agent Icon Glyph */}
        <span
          key={receiveKey > 0 ? `pop-${receiveKey}` : "steady"}
          className={"topHubIconWrap" + (receiveKey > 0 ? " hub-anim-pop" : "")}
        >
          <img
            ref={imgRef}
            src={agent.src}
            alt=""
            draggable={false}
            className={"topHubIcon " + agent.anim}
            style={{
              filter: agent.invertDark
                ? "invert(1) brightness(1.1) drop-shadow(0 1px 3px rgba(0,0,0,0.45))"
                : "drop-shadow(0 1px 3px rgba(0,0,0,0.45))",
            }}
          />
        </span>
      </div>

      {isHovered && (
        <div className="topHubTip" role="tooltip">
          <div className="topHubTipHead">
            <span
              className="topHubTipDot"
              style={{
                backgroundColor: agent.color,
                boxShadow: `0 0 6px ${agent.color}`,
              }}
            />
            <strong>{agent.name}</strong>
            <span className="topHubTipStatus" style={{ color: agent.color }}>
              {statusText}
            </span>
          </div>
          <div className="topHubTipQuota">
            5h {agent.left5h}% · 7d {agent.right7d}%
          </div>
        </div>
      )}
    </div>
  );
}

function HubStatusGlyph({ agent, vertical = false }) {
  if (agent.status === "waiting") {
    return (
      <span className="topHubDotWrap">
        <span
          className={
            "topHubDotHalo " +
            (vertical ? "hub-anim-peek-halo-v" : "hub-anim-peek-halo-h")
          }
          style={{
            borderColor: agent.color,
            boxShadow: `0 0 6px ${agent.color}`,
          }}
        />
        <span
          className="topHubDotPill"
          style={{
            backgroundColor: agent.color,
            boxShadow: `0 0 5px ${agent.color}`,
          }}
        />
      </span>
    );
  }
  if (agent.status === "error") {
    return (
      <span
        className={
          "topHubDotError " +
          (vertical ? "hub-anim-peek-error-hop-x" : "hub-anim-peek-error-hop-y")
        }
        style={{
          backgroundColor: agent.color,
          boxShadow: `0 0 6px ${agent.color}`,
        }}
      />
    );
  }
  if (agent.status === "running") {
    return (
      <span
        className={
          "topHubDotPill " +
          (vertical ? "hub-anim-peek-sheen-y" : "hub-anim-peek-sheen-x")
        }
        style={{
          backgroundColor: agent.color,
          boxShadow: `0 0 5px ${agent.color}`,
        }}
      />
    );
  }
  return (
    <span
      className="topHubDotIdle"
      style={{ backgroundColor: agent.color }}
    />
  );
}

function HubPeekDots({ vertical = false }) {
  return (
    <div className={"topHubDots" + (vertical ? " is-vertical" : "")}>
      {HUB_AGENTS.map((a) => (
        <HubStatusGlyph key={a.id} agent={a} vertical={vertical} />
      ))}
    </div>
  );
}

function useDockPhysics({ vertical = false } = {}) {
  const [hoveredId, setHoveredId] = useState(null);
  const trackRef = useRef(null);
  const slotRefs = useRef({});
  const imgRefs = useRef({});
  const pointerRef = useRef(null);
  const hoveredIdRef = useRef(null);
  const sizesRef = useRef({});
  const rafRef = useRef(0);
  const lastMsRef = useRef(0);

  const startLoop = () => {
    if (rafRef.current) return;
    lastMsRef.current = performance.now();

    const step = (now) => {
      const dt = Math.min(0.05, Math.max(0.001, (now - lastMsRef.current) / 1000));
      lastMsRef.current = now;
      const pointer = pointerRef.current;
      let stillMoving = false;
      let nearestId = null;
      let nearestDist = Infinity;

      for (let i = 0; i < HUB_AGENTS.length; i++) {
        const { id } = HUB_AGENTS[i];
        const restCenter = i * STRIDE + BASE_ICON_SIZE / 2;

        let targetSize = BASE_ICON_SIZE;
        if (pointer !== null) {
          const dist = Math.abs(pointer - restCenter);
          if (dist < nearestDist) {
            nearestDist = dist;
            nearestId = id;
          }
          const gauss = Math.exp(-((dist / GAUSSIAN_SIGMA) ** 2));
          if (gauss > 0.015) {
            targetSize = BASE_ICON_SIZE + (MAX_ICON_SIZE - BASE_ICON_SIZE) * gauss;
          }
        }

        const prevSize = sizesRef.current[id] ?? BASE_ICON_SIZE;
        const speed = targetSize > prevSize ? RAMP_IN_SPEED : RAMP_OUT_SPEED;
        const alpha = 1 - Math.exp(-speed * dt);
        let nextSize = prevSize + (targetSize - prevSize) * alpha;

        if (Math.abs(targetSize - nextSize) > 0.06) {
          stillMoving = true;
        } else {
          nextSize = targetSize;
        }
        sizesRef.current[id] = nextSize;

        const slot = slotRefs.current[id];
        if (slot) {
          const mag = (nextSize - BASE_ICON_SIZE) / (MAX_ICON_SIZE - BASE_ICON_SIZE);
          slot.style.width = `${nextSize.toFixed(2)}px`;
          slot.style.height = `${nextSize.toFixed(2)}px`;
          slot.style.zIndex = String(Math.round(10 + mag * 20));
        }

        const img = imgRefs.current[id];
        if (img) {
          const imgPx = nextSize * 0.56;
          img.style.width = `${imgPx.toFixed(2)}px`;
          img.style.height = `${imgPx.toFixed(2)}px`;
        }
      }

      const activeHover =
        pointer !== null && nearestDist < BASE_ICON_SIZE * 0.8 ? nearestId : null;
      if (activeHover !== hoveredIdRef.current) {
        hoveredIdRef.current = activeHover;
        setHoveredId(activeHover);
      }

      if (stillMoving) {
        rafRef.current = window.requestAnimationFrame(step);
      } else {
        rafRef.current = 0;
      }
    };

    rafRef.current = window.requestAnimationFrame(step);
  };

  useEffect(() => {
    return () => {
      if (rafRef.current) window.cancelAnimationFrame(rafRef.current);
    };
  }, []);

  const handleTrackMove = (e) => {
    const track = trackRef.current;
    if (!track) return;
    const rect = track.getBoundingClientRect();
    const restTotal =
      HUB_AGENTS.length * BASE_ICON_SIZE + (HUB_AGENTS.length - 1) * ICON_GAP;
    if (vertical) {
      const padTop = (rect.height - restTotal) / 2;
      pointerRef.current = e.clientY - rect.top - padTop;
    } else {
      const padLeft = (rect.width - restTotal) / 2;
      pointerRef.current = e.clientX - rect.left - padLeft;
    }
    startLoop();
  };

  const resetPointer = () => {
    pointerRef.current = null;
    startLoop();
  };

  const clearHover = () => {
    pointerRef.current = null;
    hoveredIdRef.current = null;
    setHoveredId(null);
    startLoop();
  };

  return {
    hoveredId,
    trackRef,
    slotRefs,
    imgRefs,
    handleTrackMove,
    resetPointer,
    clearHover,
  };
}

export function TopHub({ cn }) {
  const [expanded, setExpanded] = useState(false);
  const [inObserve, setInObserve] = useState(false);
  const hubRef = useRef(null);
  const leaveTimerRef = useRef(0);
  const dock = useDockPhysics({ vertical: true });

  // Show only while the #observe section is in view; fade out when scrolling past it
  useEffect(() => {
    const section = document.getElementById("observe");
    if (!section) return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        const visible = entry.isIntersecting;
        setInObserve(visible);
        if (!visible) {
          dock.clearHover();
          setExpanded(false);
        }
      },
      { rootMargin: "-18% 0px -18% 0px", threshold: 0 },
    );
    observer.observe(section);
    return () => observer.disconnect();
  }, []);

  // Collapse on outside tap for touch devices
  useEffect(() => {
    if (!expanded) return;
    const onOutside = (e) => {
      if (e.pointerType === "mouse") return;
      if (hubRef.current && !hubRef.current.contains(e.target)) {
        dock.clearHover();
        setExpanded(false);
      }
    };
    document.addEventListener("pointerdown", onOutside);
    return () => document.removeEventListener("pointerdown", onOutside);
  }, [expanded]);

  useEffect(() => {
    return () => {
      if (leaveTimerRef.current) window.clearTimeout(leaveTimerRef.current);
    };
  }, []);

  const handleEnter = () => {
    if (!inObserve) return;
    if (leaveTimerRef.current) {
      window.clearTimeout(leaveTimerRef.current);
      leaveTimerRef.current = 0;
    }
    setExpanded(true);
  };

  const handleLeave = () => {
    dock.resetPointer();
    if (leaveTimerRef.current) window.clearTimeout(leaveTimerRef.current);
    leaveTimerRef.current = window.setTimeout(() => {
      leaveTimerRef.current = 0;
      setExpanded(false);
    }, 120);
  };

  const handleTouchToggle = (e) => {
    if (e.pointerType === "mouse" || !inObserve) return;
    if (!expanded) {
      setExpanded(true);
    } else {
      dock.clearHover();
      setExpanded(false);
    }
  };

  return (
    <div
      ref={hubRef}
      className={
        "topHub" +
        (inObserve ? " is-visible" : "") +
        (expanded ? " is-expanded" : "")
      }
      onMouseEnter={handleEnter}
      onMouseLeave={handleLeave}
      onPointerDown={handleTouchToggle}
      aria-hidden="true"
    >
      <div className="topHubShell">
        <HubPeekDots vertical />
        <div
          ref={dock.trackRef}
          className="topHubTrack"
          onMouseMove={dock.handleTrackMove}
          onMouseLeave={dock.resetPointer}
        >
          {HUB_AGENTS.map((agent) => (
            <HubAgentRing
              key={agent.id}
              agent={agent}
              cn={cn}
              isHovered={expanded && dock.hoveredId === agent.id}
              dimmed={dock.hoveredId !== null && dock.hoveredId !== agent.id}
              slotRef={(el) => {
                dock.slotRefs.current[agent.id] = el;
              }}
              imgRef={(el) => {
                dock.imgRefs.current[agent.id] = el;
              }}
            />
          ))}
        </div>
      </div>
    </div>
  );
}

const SVG_NS = "http://www.w3.org/2000/svg";
const ACTIVE_PLANE_IDS = ["codex", "pi", "antigravity"];

export function HubPreview({ cn }) {
  const dock = useDockPhysics();
  const stageRef = useRef(null);
  const planeSvgRef = useRef(null);
  const hoveredIdRef = useRef(null);
  const activeCancelsRef = useRef(new Set());
  const [hovering, setHovering] = useState(false);
  const [receivePulses, setReceivePulses] = useState({});

  hoveredIdRef.current = dock.hoveredId;

  useEffect(() => {
    const activeCancels = activeCancelsRef.current;
    return () => {
      activeCancels.forEach((fn) => fn());
      activeCancels.clear();
    };
  }, []);

  useEffect(() => {
    if (!hovering) return;
    const stage = stageRef.current;
    const svg = planeSvgRef.current;
    if (!stage || !svg) return;
    if (
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      return;
    }

    const activeCancels = activeCancelsRef.current;
    let timerId = 0;

    const pickRandomPair = () => {
      const current = hoveredIdRef.current;
      const fromId =
        current && ACTIVE_PLANE_IDS.includes(current)
          ? current
          : ACTIVE_PLANE_IDS[Math.floor(Math.random() * ACTIVE_PLANE_IDS.length)];
      const others = ACTIVE_PLANE_IDS.filter((id) => id !== fromId);
      const toId = others[Math.floor(Math.random() * others.length)];
      return [fromId, toId];
    };

    const launchFlight = (fromId, toId) => {
      if (document.hidden) return;
      const trail = document.createElementNS(SVG_NS, "path");
      trail.setAttribute("fill", "none");
      trail.setAttribute("stroke", "rgba(255, 255, 255, 0.78)");
      trail.setAttribute("stroke-width", "1.4");
      trail.setAttribute("stroke-dasharray", "3.5 4");
      trail.setAttribute("stroke-linecap", "round");
      svg.appendChild(trail);

      const plane = document.createElementNS(SVG_NS, "g");
      plane.innerHTML = `
        <path
          d="M-9,-6.5 L11,0 L-9,6.5 L-5.2,0 Z"
          fill="#ffffff"
          fill-opacity="0.92"
          stroke="#221466"
          stroke-width="1.35"
          stroke-linejoin="round"
        />
        <path
          d="M-5.2,0 L11,0"
          stroke="#221466"
          stroke-width="1.3"
          stroke-linecap="round"
        />
      `;
      svg.appendChild(plane);

      const duration = 760;
      const startTime = performance.now();
      let rafId = 0;
      let finished = false;

      const cleanup = (arrived) => {
        if (finished) return;
        finished = true;
        window.cancelAnimationFrame(rafId);
        plane.remove();
        trail.remove();
        activeCancels.delete(cancel);
        if (arrived) {
          setReceivePulses((prev) => ({
            ...prev,
            [toId]: (prev[toId] ?? 0) + 1,
          }));
        }
      };
      const cancel = () => cleanup(false);
      activeCancels.add(cancel);

      const tick = (now) => {
        if (finished) return;
        const fromEl = stage.querySelector(`[data-hub-slot="${fromId}"]`);
        const toEl = stage.querySelector(`[data-hub-slot="${toId}"]`);
        if (!fromEl || !toEl) {
          cleanup(false);
          return;
        }
        const sr = stage.getBoundingClientRect();
        const fr = fromEl.getBoundingClientRect();
        const tr = toEl.getBoundingClientRect();
        if (fr.width < 4 || tr.width < 4 || sr.width < 4) {
          cleanup(false);
          return;
        }

        const x0 = fr.left - sr.left + fr.width / 2;
        const y0 = fr.top - sr.top + fr.height / 2;
        const x2 = tr.left - sr.left + tr.width / 2;
        const y2 = tr.top - sr.top + tr.height / 2;
        const dist = Math.hypot(x2 - x0, y2 - y0);
        const arcHeight = Math.max(118, Math.min(156, dist * 1.2));
        const cx = (x0 + x2) / 2;
        const cy = (y0 + y2) / 2 - arcHeight;

        const t = Math.min(1, (now - startTime) / duration);
        const e = t < 0.5 ? 2 * t * t : 1 - (-2 * t + 2) ** 2 / 2;
        const u = 1 - e;

        const x = u * u * x0 + 2 * u * e * cx + e * e * x2;
        const y = u * u * y0 + 2 * u * e * cy + e * e * y2;
        const dx = 2 * u * (cx - x0) + 2 * e * (x2 - cx);
        const dy = 2 * u * (cy - y0) + 2 * e * (y2 - cy);
        const angle = (Math.atan2(dy, dx) * 180) / Math.PI;
        const scale = 0.82 + Math.sin(e * Math.PI) * 0.32;

        trail.setAttribute(
          "d",
          `M ${x0.toFixed(1)} ${y0.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${x2.toFixed(1)} ${y2.toFixed(1)}`,
        );
        trail.setAttribute("stroke-opacity", String(Math.max(0, (1 - t) * 0.65)));
        plane.setAttribute(
          "transform",
          `translate(${x.toFixed(1)}, ${y.toFixed(1)}) rotate(${angle.toFixed(1)}) scale(${scale.toFixed(2)})`,
        );

        if (t < 1) {
          rafId = window.requestAnimationFrame(tick);
        } else {
          cleanup(true);
        }
      };

      rafId = window.requestAnimationFrame(tick);
    };

    const scheduleNext = (delayMs) => {
      timerId = window.setTimeout(() => {
        const [fromId, toId] = pickRandomPair();
        launchFlight(fromId, toId);
        scheduleNext(1800);
      }, delayMs);
    };

    scheduleNext(120);
    return () => {
      window.clearTimeout(timerId);
    };
  }, [hovering]);

  return (
    <div className="hubMonitorWrap">
      <div className="hubMonitor">
        <div
          ref={stageRef}
          className="hubShowcase"
          onMouseEnter={() => setHovering(true)}
          onMouseLeave={() => setHovering(false)}
        >
          <svg ref={planeSvgRef} className="hubPlaneLayer" aria-hidden="true" />
          <div className="hubMenuBar" aria-hidden="true">
            <div className="hubMenuLeft">
              <span className="hubMenuBrand">Rein</span>
              <span>File</span>
              <span>View</span>
            </div>
            <div className="hubShowcasePeek">
              <HubPeekDots />
            </div>
            <div className="hubMenuRight">
              <span>23:40</span>
            </div>
          </div>

          <div className="hubShowcaseCenter">
            <div className="hubShowcaseDock">
              <div
                ref={dock.trackRef}
                className="hubShowcaseTrack"
                onMouseMove={dock.handleTrackMove}
                onMouseLeave={dock.resetPointer}
              >
                {HUB_AGENTS.map((agent) => (
                  <HubAgentRing
                    key={agent.id}
                    agent={agent}
                    cn={cn}
                    isHovered={dock.hoveredId === agent.id}
                    dimmed={dock.hoveredId !== null && dock.hoveredId !== agent.id}
                    receiveKey={receivePulses[agent.id] ?? 0}
                    slotRef={(el) => {
                      dock.slotRefs.current[agent.id] = el;
                    }}
                    imgRef={(el) => {
                      dock.imgRefs.current[agent.id] = el;
                    }}
                  />
                ))}
              </div>
            </div>
          </div>

          <div className="hubShowcaseLegend">
            {HUB_AGENTS.map((a) => (
              <span key={a.id} className="hubLegendItem">
                <span className="hubLegendGlyph">
                  <HubStatusGlyph agent={a} />
                </span>
                <span>{STATUS_LABEL[a.status][cn ? "zh" : "en"]}</span>
              </span>
            ))}
          </div>
        </div>
      </div>
      <div className="hubMonitorStand" aria-hidden="true">
        <div className="hubMonitorNeck" />
        <div className="hubMonitorFoot" />
      </div>
    </div>
  );
}
