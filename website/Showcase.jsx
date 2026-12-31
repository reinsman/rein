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
// A Morse potential with the steep repulsive wall compressed to fit the stage.
function well(x) {
  const d = 1 - Math.exp(-(x - 256) / 155);
  return 257 - 148 * (d < 0 ? 1.55 * Math.tanh((d * d) / 1.55) : d * d);
}
function play(line, ball, background) {
  const guide = document.createElementNS("http://www.w3.org/2000/svg", "path");
  guide.setAttribute("d", track);
  const length = guide.getTotalLength();
  const points = Array.from({ length: 301 }, (_, i) => {
    const x = -410 + (i * 1332) / 300;
    return { x, y: well(x), end: guide.getPointAtLength((length * i) / 300) };
  });
  const start = performance.now();
  let frame;
  function draw(now) {
    const t = (now - start) / 1000;
    const lift = smooth((t - 2.2) / 1.3),
      bend = smooth((t - 3.5) / 1.6),
      morph = smooth((t - 7.6) / 2.3),
      fade = smooth((t - 9.9) / 1.25);
    const floor = 425 - 168 * lift;
    const surface = (y) => floor + (y - 257) * bend;
    line.setAttribute(
      "d",
      morph === 1
        ? track
        : points
            .map(
              ({ x, y, end }, i) =>
                (i ? "L" : "M") +
                (x + (end.x - x) * morph) +
                " " +
                (surface(y) * (1 - morph) + end.y * morph),
            )
            .join(""),
    );
    const width = 2 + 6 * lift + 30 * morph;
    line.setAttribute("stroke-width", width);
    line.setAttribute(
      "stroke",
      `rgb(${50 + 205 * fade},${34 + 130 * fade},${54 + 78 * fade})`,
    );
    const drop = clamp(t / 0.55);
    const hop = (from, duration, height) => {
      const p = clamp((t - from) / duration);
      return height * 4 * p * (1 - p);
    };
    const bounce =
      270 * (1 - drop * drop) +
      hop(0.55, 0.75, 118) +
      hop(1.3, 0.45, 42) +
      hop(1.75, 0.26, 12);
    const slide = clamp((t - 5.1) / 2.25);
    const x =
      -275 +
      905 * (1 - (1 - clamp(t / 2.2)) ** 1.5) -
      374 * smooth(slide) +
      Math.sin(slide * Math.PI * 4) * 35 * slide ** 3 * (1 - slide) * 4;
    const slope = slide === 1 ? 0 : (well(x + 1) - well(x - 1)) * 0.5 * bend;
    const radius = 36 + 4 * morph;
    const y = surface(well(x)) - 40 - bounce + 3 * (1 - lift);
    const norm = Math.hypot(1, slope);
    ball.setAttribute(
      "transform",
      `translate(${x + (40 * slope) / norm} ${y + 40 * (1 - 1 / norm)}) rotate(${((x - 256) * 180) / (36 * Math.PI)})`,
    );
    ball.firstChild.setAttribute("r", radius);
    ball.firstChild.setAttribute(
      "fill",
      `rgb(${237 + 18 * fade},${109 + 133 * fade},${73 + 162 * fade})`,
    );
    ball.lastChild.setAttribute("opacity", 0.65 * (1 - morph));
    background.setAttribute("opacity", fade);
    if (t < 11.2) frame = requestAnimationFrame(draw);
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
          <button className="more shrink-0" onClick={() => replay(run + 1)}>
            {cn ? "重播动画" : "Replay motion"} ↻
          </button>
        )}
      </div>
      <div className="drawing" ref={ref}>
        <svg
          viewBox="-430 -30 1372 580"
          role="img"
          aria-label={
            cn
              ? "球沿引力曲线滑入势阱，曲线收拢成 R"
              : "A ball settles in a potential well as the curve folds into an R"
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
            fill="none"
          />
          <g
            ref={ball}
            transform={reduced ? "translate(256 217)" : "translate(-275 118)"}
          >
            <circle r="40" fill="#fff2eb" />
            <circle cx="0" cy="-22" r="5" opacity="0" fill="white" />
          </g>
        </svg>
      </div>
    </section>
  );
}
