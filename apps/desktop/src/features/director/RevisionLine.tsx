/**
 * The line on a proposal the Director made to replace one that failed when
 * the person applied it: "New", and which proposal it replaces and why that
 * one failed, so the person does not take it for the card they already
 * tried (`riddle_agent::repair`).
 */
import { RefreshCw } from 'lucide-react'
import type { PendingAction } from '@/bindings/PendingAction'
import { Chip } from '@/components/ui/Chip'

export function RevisionLine({ p }: { p: PendingAction }) {
  if (!p.revises) return null
  return (
    <div className="mt-1 flex flex-wrap items-center gap-1.5 text-clay" role="note">
      <Chip tone="ok">
        <RefreshCw className="size-3" /> New
      </Chip>
      <span className="selectable">
        Replaces “{p.revises.summary}”, which failed: {p.revises.error}
      </span>
    </div>
  )
}
