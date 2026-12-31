import { useState, useMemo } from "react";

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
      items: g
        .slice(3)
        .map((entry, j) => ({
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
              className="absolute bottom-3 left-3 right-32 text-xs bg-white"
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
