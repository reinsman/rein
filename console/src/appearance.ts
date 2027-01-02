import { useLayoutEffect, useMemo } from 'react'
import { useMediaQuery } from '@mui/material'
import { createReinTheme } from './theme'

export type Mode = 'light' | 'dark'
export interface Colors {
  primary: string
  accent: string
  foreground: string
  background: string
  sidebar: string
}
export interface Decoration {
  image: string
  opacity: number
  size: number
  position: 'top' | 'center' | 'bottom'
  tint: 'original' | 'primary' | 'accent'
}
export type Palette = Colors & { decoration?: Decoration }
export type Appearance = { name: string; light: Palette; dark: Palette }
function palette(
  primary: string,
  accent: string,
  foreground: string,
  background: string,
  sidebar: string,
): Palette {
  return { primary, accent, foreground, background, sidebar }
}
export const builtins: Record<string, Appearance> = {
  rein: {
    name: 'Rein',
    light: palette('#FFA484', '#93DACE', '#302823', '#FCF8F1', '#2D2033'),
    dark: palette('#FFA484', '#93DACE', '#F3EDE5', '#211E1B', '#1B151E'),
  },
  paper: {
    name: '宣纸朱砂',
    light: palette('#C33624', '#493933', '#302C27', '#FCFAF5', '#F1EEE6'),
    dark: palette('#F57B61', '#E8CFA9', '#EFE8DA', '#221F1B', '#191714'),
  },
  porcelain: {
    name: '雪瓷绛红',
    light: palette('#A62639', '#42434D', '#202126', '#FFFFFF', '#F6F6F7'),
    dark: palette('#EA7589', '#D0D2DC', '#ECECF0', '#191A1D', '#111215'),
  },
  ram: {
    name: '羊羊得意',
    light: palette('#F3C875', '#FFF1D3', '#392B27', '#FFFBF2', '#70262B'),
    dark: palette('#EEC67B', '#FFF1D3', '#FBEDDA', '#241D1B', '#471D23'),
  },
  classic: {
    name: '经典黑白',
    light: palette('#181818', '#626262', '#222222', '#FFFFFF', '#F7F7F7'),
    dark: palette('#F4F4F4', '#ACACAC', '#EEEEEE', '#181818', '#101010'),
  },
  monokai: {
    name: 'Monokai',
    light: palette('#BA1858', '#537B09', '#292A25', '#FAFAF6', '#EFEEE7'),
    dark: palette('#F92672', '#A6E22E', '#F8F8F2', '#272822', '#1E1F1C'),
  },
  dimmed: {
    name: 'Monokai Dimmed',
    light: palette('#906E13', '#38688D', '#353638', '#F8F8F7', '#EBEBEA'),
    dark: palette('#D0B344', '#6089B4', '#C5C8C6', '#1E1E1E', '#272727'),
  },
  solar: {
    name: 'Solarized Dark',
    light: palette('#147870', '#226DA2', '#52686D', '#FDF6E3', '#EEE8D5'),
    dark: palette('#2AA198', '#268BD2', '#839496', '#002B36', '#00212B'),
  },
  night: {
    name: 'Tomorrow Night Blue',
    light: palette('#315F98', '#B34658', '#16304F', '#F8FBFF', '#E8EFF9'),
    dark: palette('#BBDAFF', '#FF9DA4', '#FFFFFF', '#002451', '#001C40'),
  },
}
export const editorThemes = ['monokai', 'dimmed', 'solar', 'night']
const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16))
function luminance(hex: string) {
  return rgb(hex).reduce((sum, value, i) => {
    const c = value / 255
    return (
      sum + [0.2126, 0.7152, 0.0722][i] * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)
    )
  }, 0)
}
function mix(a: string, b: string, amount: number) {
  const end = rgb(b)
  return (
    '#' +
    rgb(a)
      .map((v, i) =>
        Math.round(v + (end[i] - v) * amount)
          .toString(16)
          .padStart(2, '0'),
      )
      .join('')
  )
}
function readable(color: string, background: string, minimum = 4.5) {
  const base = luminance(background) + 0.05
  const target = base > 0.229 ? '#000000' : '#ffffff'
  for (let i = 0; i <= 100; i += 2) {
    const candidate = mix(color, target, i / 100)
    const ratio = (luminance(candidate) + 0.05) / base
    if (Math.max(ratio, 1 / ratio) >= minimum) return candidate
  }
  return target
}
export function tokens(p: Palette, mode: Mode) {
  const { background, primary, sidebar, accent } = p
  const foreground = readable(p.foreground, background)
  // Keep the softer monochrome surfaces when duplicating the classic palette.
  const classic = builtins.classic[mode]
  const matchesClassic = (key: keyof Colors) => p[key].toUpperCase() === classic[key]
  const monochrome = matchesClassic('primary')
  const selected = mix(
    background,
    primary,
    monochrome && matchesClassic('background') ? 0.07 : 0.17,
  )
  const sidebarAccent = mix(sidebar, primary, monochrome && matchesClassic('sidebar') ? 0.1 : 0.21)
  const sidebarText = readable('#f5f3f6', sidebar, 7)
  const dark = mode === 'dark'
  return {
    'completed-surface': dark ? '#18332a' : '#f3fbf7',
    'failed-surface': dark ? '#402327' : '#fdf5f5',
    'running-surface': dark ? '#202d40' : '#f5f9ff',
    'waiting-surface': dark ? '#3c301b' : '#fff9eb',
    background,
    foreground,
    primary,
    sidebar,
    'primary-foreground': monochrome && !dark ? '#ffffff' : readable('#231429', primary),
    'primary-text': readable(primary, background),
    'active-line': primary + '12',
    'rein-accent': accent,
    reference: readable(readable(accent, background), selected),
    'sidebar-foreground': sidebarText,
    'sidebar-muted': mix(sidebarText, sidebar, 0.25),
    'sidebar-accent': sidebarAccent,
    'sidebar-active': readable(primary, sidebarAccent),
    'sidebar-border': mix(sidebar, sidebarText, 0.14),
    'sidebar-hover': mix(sidebar, sidebarText, 0.08),
    'sidebar-filter': luminance(sidebar) < 0.18 ? 'brightness(0) invert(.88)' : 'none',
    border: mix(background, foreground, 0.13),
    input: mix(background, foreground, 0.21),
    muted: mix(background, foreground, 0.055),
    secondary: mix(background, foreground, 0.68),
    card: dark ? mix(background, foreground, 0.05) : mix(background, '#ffffff', 0.45),
    accent: mix(background, foreground, 0.085),
    selected,
  }
}
export function useAppearance(appearance: string, theme: Appearance) {
  const systemDark = useMediaQuery('(prefers-color-scheme: dark)', { noSsr: true })
  const mode: Mode =
    appearance === '深色' || (appearance === '跟随系统' && systemDark) ? 'dark' : 'light'
  const palette = theme[mode]
  const colors = useMemo(() => tokens(palette, mode), [palette, mode])
  useLayoutEffect(() => {
    const root = document.documentElement
    root.dataset.mode = mode
    root.style.colorScheme = mode
    for (const [key, color] of Object.entries(colors)) root.style.setProperty('--' + key, color)
  }, [mode, colors])
  const mui = useMemo(() => createReinTheme(mode, colors), [mode, colors])
  return { mode, mui, palette }
}
for (const mode of ['light', 'dark'] as const) {
  builtins.ram[mode].decoration = {
    image: '/icons/ram.svg',
    opacity: 45,
    size: 49,
    position: 'center',
    tint: 'original',
  }
}
