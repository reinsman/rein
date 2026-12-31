import { useState, useRef, useEffect } from "react";
import { useReducedMotion, useInView } from "motion/react";
import logo from "./rein.svg?raw";

const examples = {
  Agents: [
    "List enabled agents, then group them by provider.",
    "agent ls --enabled true --json",
    "agent ls --count --group-by provider --json",
  ],
  Tasks: [
    "Check the queue, then narrow it to coding work.",
    "todo list --count --group-by status --json",
    "todo list --role coding --limit 5 --json",
  ],
  Diagnostics: [
    "Check the daemon and inspect the five most recent failed runs.",
    "daemon status",
    "run list --state failed --limit 5 --json",
  ],
};
export function Terminal({ cn }) {
  const [tab, setTab] = useState("Agents");
  const [notice, setNotice] = useState("Copy");
  const [hint, ...commands] = examples[tab];
  const labels = {
    Agents: "智能体",
    Tasks: "任务",
    Diagnostics: "诊断",
    Copy: "复制",
    Copied: "已复制",
    "Select text to copy": "请选中文字复制",
  };
  const hints = {
    Agents: "查看已启用的智能体，再按提供方统计数量。",
    Tasks: "按状态统计任务，再列出五项编码任务。",
    Diagnostics: "检查后台服务状态，查看最近五次失败的运行。",
  };
  const lines = commands.map((c) => "rein " + c);
  async function copy() {
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      setNotice("Copied");
    } catch {
      setNotice("Select text to copy");
    }
  }
  return (
    <div className="terminal">
      <div className="flex flex-wrap gap-x-5">
        {Object.keys(examples).map((key) => (
          <button
            key={cn ? labels[key] : key}
            aria-pressed={key === tab}
            onClick={() => {
              setTab(key);
              setNotice("Copy");
            }}
          >
            {cn ? labels[key] : key}
          </button>
        ))}
      </div>
      <div className="shell">
        <div className="flex justify-between border-b border-white/15 pb-4">
          <span>rein / CLI</span>
          <button onClick={copy} aria-live="polite">
            {cn ? labels[notice] : notice}
          </button>
        </div>
        <div aria-live="polite">
          <p>{cn ? hints[tab] : hint}</p>
          {lines.map((line) => (
            <code key={line}>{line}</code>
          ))}
        </div>
      </div>
    </div>
  );
}

// Reuse the exact arcs of the app icon for both the stroke and the moving agent.
const track = new DOMParser()
  .parseFromString(logo, "image/svg+xml")
  .querySelector("path")
  .getAttribute("d");
const clamp = (x) => Math.min(1, Math.max(0, x));
const smooth = (x) => clamp(x) ** 2 * (3 - 2 * clamp(x));
// Move the minimum ahead of the dot. Its horizontal speed always points
// downhill, even as the well reverses direction and loses amplitude.
function descent(p) {
  const phase = 4 * Math.PI * p;
  const envelope = (1 - p) ** 2;
  const x = 256 + 374 * envelope * Math.cos(phase);
  const velocity =
    -374 *
    (1 - p) *
    (2 * Math.cos(phase) + 4 * Math.PI * (1 - p) * Math.sin(phase));
  const center = x + 115 * Math.tanh(velocity / 1400);
  const depth = 225 + 55 * Math.cos(phase);
  const span = 195 + 30 * Math.sin(phase);
  const profile = (u) => depth * Math.exp(-(((u - center) / span) ** 2));
  const slope = (profile(x + 0.1) - profile(x - 0.1)) * 5;
  return { x, profile, slope };
}
function play(line, dot, background) {
  const guide = document.createElementNS("http://www.w3.org/2000/svg", "path");
  guide.setAttribute("d", track);
  const length = guide.getTotalLength();
  // Trace the well from right to left so both paths wind clockwise.
  // Unwrap each angle across ±π before blending around the stationary dot.
  const settled = descent(1);
  let lastAngle = 0;
  const samples = Array.from({ length: 401 }, (_, i) => {
    const u = 922 - (i * 1332) / 400;
    const v = 40.1 + settled.profile(u) - settled.profile(256);
    const startAngle = Math.atan2(v, u - 256) + (u < 256 && v < 0 ? 2 * Math.PI : 0);
    const end = guide.getPointAtLength((length * i) / 400);
    const angle = Math.atan2(end.y - 217, end.x - 256);
    lastAngle = angle + 2 * Math.PI * Math.round((lastAngle - angle) / (2 * Math.PI));
    const radius = Math.hypot(u - 256, v);
    const endRadius = Math.hypot(end.x - 256, end.y - 217);
    return { u, startAngle, endAngle: lastAngle, radius, endRadius };
  });
  const start = performance.now();
  let frame;
  function draw(now) {
    const t = (now - start) / 1000;
    const lift = smooth((t - 2.2) / 1.8);
    const bend = smooth((t - 3) / 1.3);
    const p = smooth((t - 4.3) / 4.7);
    const morph = smooth((t - 9.6) / 2.2);
    const fade = smooth((t - 11.8) / 1);
    const { x, profile, slope } = descent(p);
    const contact = t < 2.2 ? -275 + 905 * (1 - (1 - t / 2.2) ** 1.5) : x;
    const normal = Math.hypot(1, slope * bend);
    const offset = 37.1 + 3 * lift;
    const height = 388 - 315 * lift + 144 * (1 - (1 - p) ** 2);
    const base = height + offset / normal - profile(contact) * bend;
    const surface = (u) => base + profile(u) * bend;
    line.setAttribute(
      "d",
      morph === 1
        ? track
        : samples
            .map(({ u, startAngle, endAngle, radius, endRadius }, i) => {
              const command = i ? "L" : "M";
              if (!morph) return command + u + " " + surface(u);
              // Interpolating radii keeps the full stroke outside the dot.
              const r = radius + (endRadius - radius) * morph;
              const angle = startAngle + (endAngle - startAngle) * morph;
              return command + (256 + r * Math.cos(angle)) + " " + (217 + r * Math.sin(angle));
            })
            .join(""),
    );
    line.setAttribute("stroke-width", 2 + 6 * lift + 30 * morph);
    line.setAttribute(
      "stroke",
      `rgb(${50 + 205 * fade},${34 + 130 * fade},${54 + 78 * fade})`,
    );
    // All flights share the same acceleration. Each impact reduces flight time.
    const gravity = (2 * 270) / 0.55 ** 2;
    let bounce = 270 - 0.5 * gravity * t * t;
    let elapsed = t - 0.55;
    if (elapsed >= 0) {
      bounce = 0;
      for (const duration of [0.75, 0.45, 0.26, 0.14]) {
        if (elapsed < duration) {
          bounce = 0.5 * gravity * elapsed * (duration - elapsed);
          break;
        }
        elapsed -= duration;
      }
    }
    dot.setAttribute(
      "transform",
      `translate(${contact + (offset * slope * bend) / normal} ${height - bounce})`,
    );
    dot.firstChild.setAttribute("r", 36 + 4 * morph);
    dot.firstChild.setAttribute(
      "fill",
      `rgb(${237 + 18 * fade},${109 + 133 * fade},${73 + 162 * fade})`,
    );
    background.setAttribute("opacity", fade);
    if (t < 12.85) frame = requestAnimationFrame(draw);
  }
  draw(start);
  return () => cancelAnimationFrame(frame);
}
export function Direction({ cn }) {
  const ref = useRef(null),
    line = useRef(null),
    ball = useRef(null),
    bg = useRef(null);
  const visible = useInView(ref, { once: true, amount: 0.4 });
  const reduced = useReducedMotion();
  const [run, replay] = useState(0);
  useEffect(() => {
    if (visible && !reduced)
      return play(line.current, ball.current, bg.current);
  }, [visible, reduced, run]);
  return (
    <section className="wrap direction">
      <div className="flex items-center justify-between gap-4">
        <h2>{cn ? "智能，也需要方向。" : "Intelligence needs direction."}</h2>
        {!reduced && (
          <button
            className="replay shrink-0"
            aria-label={cn ? "重播" : "Replay"}
            onClick={() => replay(run + 1)}
          >
            <svg
              width="22"
              height="22"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.6"
              aria-hidden="true"
            >
              <path d="M4 11a8 8 0 1 1 2 6M4 5v6h6" />
            </svg>
          </button>
        )}
      </div>
      <div className="drawing" ref={ref}>
        <svg
          viewBox="-430 -140 1372 760"
          role="img"
          aria-label={
            cn
              ? "圆点沿引力曲线滑入势阱，曲线收拢成 R"
              : "A dot settles in a potential well as the curve folds into an R"
          }
        >
          <rect
            ref={bg}
            width="512"
            height="512"
            rx="112"
            opacity={reduced ? 1 : 0}
            fill="#231429"
          />
          <path
            ref={line}
            d={reduced ? track : "M-410 425H922"}
            stroke={reduced ? "#ffa484" : "#322236"}
            strokeWidth={reduced ? 38 : 2}
            fill="none" strokeLinejoin="round"
          />
          <g
            ref={ball}
            transform={reduced ? "translate(256 217)" : "translate(-275 118)"}
          >
            <circle r="40" fill="#fff2eb" />
          </g>
        </svg>
      </div>
    </section>
  );
}
