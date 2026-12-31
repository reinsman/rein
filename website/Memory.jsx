import { useState, useMemo } from "react";

// Same agent → branch → record model and palette as console/MemoryGraph.
const groups = [
  [
    "#206854",
    "偏好",
    "Preferences",
    [
      "结论先行",
      "Lead with results",
      "先说结果和风险，细节按需展开。",
      "Start with results and risks. Keep details optional.",
    ],
    [
      "架构图用 Mermaid",
      "Mermaid diagrams",
      "讨论服务调用时，先画一张简洁的 Mermaid 图。",
      "Sketch service calls in Mermaid before explaining them.",
    ],
  ],
  [
    "#205b96",
    "设计风格",
    "Design",
    [
      "暖白与石墨黑",
      "Warm white",
      "用暖白做底色，石墨黑排正文，橙色标记选中状态。",
      "Use warm white, graphite text and orange accents.",
    ],
    [
      "轻阴影",
      "Soft shadows",
      "产品截图保留原始比例，用柔和阴影区分层次。",
      "Keep screenshots proportional and use soft shadows.",
    ],
  ],
  [
    "#7b5413",
    "决策",
    "Decisions",
    [
      "默认中文",
      "Chinese first",
      "官网默认中文，顶栏保留英文切换。",
      "Open in Chinese with English available in the header.",
    ],
    [
      "角色可兼任",
      "Multiple roles",
      "同一个智能体可以同时承担多个角色。",
      "An agent can take on several roles.",
    ],
  ],
  [
    "#5c4b91",
    "事实",
    "Facts",
    [
      "Apple 芯片",
      "Apple silicon",
      "首个 Mac 安装包面向 Apple 芯片。",
      "The first Mac build targets Apple silicon.",
    ],
    [
      "图标半径",
      "Mark geometry",
      "R 图标的中心圆点半径为 40，圆心位于 (256, 217)。",
      "The dot has radius 40 and sits at (256, 217).",
    ],
  ],
];
import { MemoryGraph } from "../console/src/components/MemoryGraph";
import { MemoryBubbles } from "../console/src/components/MemoryBubbles";
import "./memory.css";

export default function Memory({ cn, stick }) {
  const [selection, select] = useState();
  const [detail, setDetail] = useState("");
  const { branches, items } = useMemo(() => {
    const lang = cn ? 0 : 1;
    const branches = groups.map((g, i) => ({
      id: ["projects", "specs", "requirements", "tasks"][i],
      label: g[1 + lang],
      items: g.slice(3).map((entry, j) => ({
        id: String(i * 2 + j),
        title: entry[lang],
        summary: entry[2 + lang],
      })),
    }));
    const items = branches.flatMap((branch, i) =>
      branch.items.map((item) => ({
        ...item,
        cardId: item.id,
        tone: ["green", "blue", "gold", "violet"][i],
        category: branch.label,
      })),
    );
    return { branches, items };
  }, [cn]);
  return (
    <div className="memoryDemo">
      {stick ? (
        <MemoryBubbles
          toolbar={null}
          items={items}
          selection={selection}
          suspended={false}
          onSelect={(item) => select({ cardId: item.id })}
          onClear={() => select(undefined)}
        />
      ) : (
        <>
          <MemoryGraph
            agent="Peter"
            ready
            zoomable={false}
            branches={branches}
            onBranch={(id) =>
              setDetail(
                branches
                  .find((b) => b.id === id)
                  ?.items.map((i) => i.title)
                  .join(" · "),
              )
            }
            onItem={(_, id) => setDetail(items[Number(id)].summary)}
          />
          {detail && (
            <div
              className="absolute bottom-3 left-3 right-3 text-xs bg-white"
              aria-live="polite"
            >
              {detail}
            </div>
          )}
        </>
      )}
    </div>
  );
}
