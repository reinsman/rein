import './ReinLogo.css'

const curve = 'M148 422V217 A108 108 0 1 1 286.24 320.68 A42 42 0 0 0 298 403H383'

export function ReinLogo() {
  return (
    <svg className="rein-logo" width="26" height="26" viewBox="0 0 512 512" aria-hidden="true">
      <rect width="512" height="512" rx="112" fill="#231429" />
      <g fill="none" stroke="#ffa484" strokeWidth="38">
        <path className="rein-halo" d={curve} strokeWidth="60" />
        <path d={curve} />
        <path className="rein-glint" d={curve} pathLength="100" stroke="#fff6da" />
      </g>
      <circle className="rein-dot" cx="256" cy="217" r="40" fill="#fff2eb" />
    </svg>
  )
}
