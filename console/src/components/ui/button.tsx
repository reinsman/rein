import type { ComponentProps } from 'react'
import { Slot } from '@radix-ui/react-slot'
import { cva, type VariantProps } from 'class-variance-authority'
import { twMerge } from 'tailwind-merge'
import { clsx } from 'clsx'

const variants = cva(
  'inline-flex shrink-0 items-center justify-center gap-2 rounded-md text-sm font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 disabled:pointer-events-none disabled:opacity-50',
  {
    variants: {
      variant: {
        default: 'border-0 bg-primary text-primary-foreground hover:opacity-90',
        outline: 'border border-solid border-border bg-transparent hover:bg-accent',
        ghost: 'border-0 bg-transparent hover:bg-accent',
      },
      size: { default: 'h-8 px-3', icon: 'size-8 p-0' },
    },
    defaultVariants: { variant: 'default', size: 'default' },
  },
)
export function Button({
  asChild,
  variant,
  size,
  className,
  type = 'button',
  ...props
}: ComponentProps<'button'> & VariantProps<typeof variants> & { asChild?: boolean }) {
  const Comp = asChild ? Slot : 'button'
  return (
    <Comp
      data-slot="button"
      type={asChild ? undefined : type}
      className={twMerge(clsx(variants({ variant, size }), className))}
      {...props}
    />
  )
}
