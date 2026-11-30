/**
 * The composer's Send (docs/DAILY_DRIVER_PLAN.md §8): one primary button
 * and, beside it, the arrow that opens Send later: tomorrow morning,
 * Monday morning, or a time you pick. With the undo-send delay on the
 * delay is the confirmation (the toast after Send counts it down); off,
 * Send… opens the dialog that shows the real recipients. The picker is a
 * small dialog with a `datetime-local` field; `⌘⇧↵` opens it.
 */
import { useState } from 'react'
import { ChevronDown, Clock, Send } from 'lucide-react'
import { fmtSendAt, fromLocalInput, sendLaterOptions, toLocalInput } from '@/lib/outgoing'
import { keyHint } from '@/lib/shortcuts'
import { Button } from '@/components/ui/Button'
import { Dialog } from '@/components/ui/Dialog'
import { Input } from '@/components/ui/Field'
import { Menu } from '@/components/ui/Menu'

export interface SendControlsProps {
  disabledReason: string | null
  sending: boolean
  /** The undo-send delay, in seconds; 0 is off and Send asks first. */
  delaySeconds: number
  /** Sending applies a Director proposal (always the dialog, never scheduled). */
  pending: boolean
  onSend: () => void
  onSendLater: (sendAt: string) => void
  pickerOpen: boolean
  onPickerOpen: (open: boolean) => void
}

export function SendControls({ disabledReason, sending, delaySeconds, pending, onSend, onSendLater, pickerOpen, onPickerOpen }: SendControlsProps) {
  const asks = pending || delaySeconds === 0
  const title = pending ? `Send: applies the Director’s proposal; the dialog shows the real recipients first (${keyHint('send')})` : asks ? `Send; the dialog shows the real recipients first (${keyHint('send')})` : `Send; the toast gives you ${delaySeconds} s to undo (${keyHint('send')})`
  const laterReason = pending ? 'A Director proposal is sent now or declined' : disabledReason
  return (
    <span className="inline-flex items-stretch">
      <Button size="sm" variant="primary" icon={<Send />} busy={sending} busyLabel="Sending…" onClick={onSend} disabledReason={disabledReason} title={title} className="rounded-r-none">
        {asks ? 'Send…' : 'Send'}
      </Button>
      <Menu
        label="Send later"
        align="end"
        items={[
          ...sendLaterOptions().map((o) => ({ label: o.label, hint: fmtSendAt(o.sendAt), hintKind: 'text' as const, onSelect: () => onSendLater(o.sendAt) })),
          'separator',
          { label: 'Pick a time…', hint: keyHint('send_later'), onSelect: () => onPickerOpen(true) },
        ]}
        trigger={<Button size="sm" variant="primary" icon={<ChevronDown />} disabledReason={laterReason} title={`Send later: tomorrow morning, Monday morning, or a time you pick (${keyHint('send_later')})`} aria-label="Send later" className="-ml-px rounded-l-none border-l-paper/40 px-1" />}
      />
      {pickerOpen ? <SendLaterDialog onClose={() => onPickerOpen(false)} onPick={onSendLater} /> : null}
    </span>
  )
}

function SendLaterDialog({ onClose, onPick }: { onClose: () => void; onPick: (sendAt: string) => void }) {
  const [value, setValue] = useState(() => {
    const d = new Date()
    d.setDate(d.getDate() + 1)
    d.setHours(8, 0, 0, 0)
    return toLocalInput(d)
  })
  const iso = fromLocalInput(value)
  const past = !!iso && new Date(iso).getTime() < Date.now() + 60_000
  const reason = !iso ? 'Choose a date and time' : past ? 'The time has passed; pick one at least a minute away' : null
  const go = () => {
    if (reason || !iso) return
    onClose()
    onPick(iso)
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="Send later"
      description="The message waits in the Outbox and goes at this time; if Riddle is closed then, it goes on the next launch. Opening it from the Outbox cancels the send."
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" icon={<Clock />} onClick={go} disabledReason={reason}>
            {iso && !reason ? `Send ${fmtSendAt(iso)}` : 'Send later'}
          </Button>
        </>
      }
    >
      <Input
        type="datetime-local"
        autoFocus
        value={value}
        min={toLocalInput(new Date())}
        onChange={(e) => setValue(e.target.value)}
        aria-label="Send at"
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault()
            go()
          }
        }}
      />
    </Dialog>
  )
}
