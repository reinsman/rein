import { WrapText } from 'lucide-react'
import './TaskChanges.css'

export function DiffControls({
  split,
  wrap,
  setSplit,
  setWrap,
}: {
  split: boolean
  wrap: boolean
  setSplit: (value: boolean) => void
  setWrap: (value: boolean) => void
}) {
  return (
    <>
      <div className="changes-mode">
        {['统一', '并排'].map((label, i) => (
          <button key={label} aria-pressed={split === !!i} onClick={() => setSplit(!!i)}>
            {label}
          </button>
        ))}
      </div>
      <button
        title="自动换行"
        aria-label="自动换行"
        aria-pressed={wrap}
        onClick={() => setWrap(!wrap)}
      >
        <WrapText size={15} />
      </button>
    </>
  )
}
