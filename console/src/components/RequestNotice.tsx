import { Alert, Button, Stack, Typography } from '@mui/material'
import type { RequestAction } from './requestSlot'
export function RequestNotice({
  text,
  busy,
  act,
}: {
  text: string
  busy: boolean
  act: (action: RequestAction) => void
}) {
  return (
    <Alert severity="warning" role="status" sx={{ '& .MuiAlert-message': { minWidth: 0 } }}>
      <Typography variant="body2" noWrap title={text}>
        提交待确认 · {text}
      </Typography>
      <Stack direction="row" sx={{ flexWrap: 'wrap' }}>
        <Button size="small" disabled={busy} onClick={() => act('check')}>
          查结果
        </Button>
        <Button size="small" disabled={busy} onClick={() => act('retry')}>
          重试原消息
        </Button>
        <Button size="small" disabled={busy} onClick={() => act('discard')}>
          放弃未提交消息
        </Button>
      </Stack>
    </Alert>
  )
}
