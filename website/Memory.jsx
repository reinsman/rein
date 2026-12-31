import { useState } from "react";

// Same agent → branch → record model and palette as console/MemoryGraph.
const groups = [
  [
    "#206854",
    "项目",
    "Projects",
    [
      "Rein 官网",
      "Rein site",
      "首页默认中文，支持切换英文。",
      "The site opens in Chinese and supports English.",
    ],
    [
      "桌面端",
      "Desktop",
      "首个安装包面向 Apple 芯片。",
      "Target Apple silicon for the first package.",
    ],
  ],
  [
    "#205b96",
    "规格",
    "Specs",
    [
      "图标曲线",
      "Logo path",
      "两段圆弧在反弯点共切。",
      "Both arcs share a tangent at the join.",
    ],
    [
      "滚动动效",
      "Motion",
      "开启减少动态效果时直接展示图标。",
      "Show the final mark for reduced motion.",
    ],
  ],
  [
    "#7b5413",
    "需求",
    "Requirements",
    [
      "双栏对话",
      "Side chat",
      "主对话和追问并排展示。",
      "Keep follow-up questions alongside the main chat.",
    ],
    [
      "记忆视图",
      "Memory",
      "在图谱、浮动贴与设置之间切换。",
      "Switch between graph, bubbles and settings.",
    ],
  ],
  [
    "#5c4b91",
    "任务",
    "Tasks",
    [
      "验证构建",
      "Build check",
      "在 website 目录运行 npm run build。",
      "Run npm run build in website.",
    ],
    [
      "检查布局",
      "Layout QA",
      "检查手机和桌面的阅读顺序。",
      "Check reading order on mobile and desktop.",
    ],
  ],
];
export default function Memory({ cn, stick }) {
  const [selected, set] = useState(null);
  const [paused, pause] = useState(false);
  const [zoom, scale] = useState(1);
  const lang = cn ? 0 : 1;
  const records = groups.flatMap((g) => g.slice(3));
  const active = records[selected];
  const group = groups[Math.floor(selected / 2)];
  return (
    <div className="memoryDemo">
      <div className="flex justify-between items-center px-4 h-12 text-xs text-stone-600">
        OpenViking · {cn ? "示例记忆" : "Sample memories"}
        {stick ? (
          <button
            className="motion-reduce:hidden"
            onClick={() => pause(!paused)}
          >
            {paused ? (cn ? "继续" : "Resume") : cn ? "暂停" : "Pause"}
          </button>
        ) : (
          <div className="flex gap-4 items-center">
            <button
              aria-label={cn ? "缩小" : "Zoom out"}
              onClick={() => scale(Math.max(0.8, zoom - 0.1))}
            >
              −
            </button>
            <button onClick={() => scale(1)}>{Math.round(zoom * 100)}%</button>
            <button
              aria-label={cn ? "放大" : "Zoom in"}
              onClick={() => scale(Math.min(1.6, zoom + 0.1))}
            >
              ＋
            </button>
          </div>
        )}
      </div>
      {stick ? (
        <div className={"floatField " + (paused ? "paused" : "")}>
          {records.map((r, i) => (
            <button
              key={i}
              onClick={() => {
                set(i);
                pause(true);
              }}
              style={{
                "--lane": (i % 2) * 46 + 5 + "%",
                "--phase": -(i * 0.84 + 0.38) + "s",
                "--tone": groups[Math.floor(i / 2)][0],
              }}
            >
              {r[lang]}
            </button>
          ))}
        </div>
      ) : (
        <div className="graphField">
          <div
            className="map"
            style={{ width: zoom * 100 + "%", height: zoom * 100 + "%" }}
          >
            <svg
              className="absolute inset-0 w-full h-full"
              viewBox="0 0 100 100"
              preserveAspectRatio="none"
              aria-hidden="true"
            >
              {groups.map(([color], i) => {
                const x = i % 2 ? 71 : 29,
                  y = i < 2 ? 31 : 69;
                return (
                  <path
                    key={i}
                    d={`M50 50 L${x} ${y} l-14 ${i < 2 ? -16 : 16} M${x} ${y} l12 ${i < 2 ? -20 : 20}`}
                    fill="none"
                    stroke={
                      selected !== null && Math.floor(selected / 2) === i
                        ? color
                        : "#cfd4dc"
                    }
                    strokeWidth="1.2"
                    vectorEffect="non-scaling-stroke"
                  />
                );
              })}
            </svg>
            <button className="rootNode" onClick={() => set(null)}>
              Peter
            </button>
            {groups.map((g, i) => (
              <button
                key={i}
                style={{
                  left: i % 2 ? "71%" : "29%",
                  top: i < 2 ? "31%" : "69%",
                  color: g[0],
                }}
                onClick={() => set(i * 2)}
              >
                {g[1 + lang]}
              </button>
            ))}
            {records.map((r, i) => (
              <button
                key={i}
                className={selected === i ? "chosen" : ""}
                style={{
                  left: [15, 41, 57, 83][i % 4] + "%",
                  top: (i < 4 ? (i % 2 ? 11 : 15) : i % 2 ? 89 : 85) + "%",
                }}
                onClick={() => set(i)}
              >
                {r[lang]}
              </button>
            ))}
          </div>
        </div>
      )}
      <div className="detail" aria-live="polite">
        {active ? (
          <>
            <b style={{ color: group[0] }}>
              {group[1 + lang]} · {active[lang]}
            </b>
            <div>{active[2 + lang]}</div>
          </>
        ) : cn ? (
          "选择一条记忆，查看智能体记住的细节。"
        ) : (
          "Select a memory to inspect its details."
        )}
      </div>
    </div>
  );
}
