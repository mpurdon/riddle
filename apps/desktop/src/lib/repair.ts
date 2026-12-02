/**
 * What the person is told as the Director repairs a proposal that failed
 * when they applied it (`riddle_agent::repair`). The backend decides
 * whether to repair and sends `director_repair` at each step; this turns a
 * step into the toast. The native notification, for when the window is
 * behind, is worded in Rust (`riddle_app::notify::repair_notification`)
 * and names no proposal; in the window the summary is fine to show.
 */
import type { RepairStage } from '@/bindings/RepairStage'
import type { Toast } from './stores'

export interface RepairToast {
  title: string
  body: string
  kind: Toast['kind']
}

export function repairToast(summary: string, stage: RepairStage): RepairToast {
  switch (stage.stage) {
    case 'started':
      return { title: `“${summary}” failed to apply`, body: 'The Director is working on a corrected proposal.', kind: 'warn' }
    case 'proposed':
      return {
        title: stage.count === 1 ? 'The Director has a new proposal' : `The Director has ${stage.count} new proposals`,
        body: `It replaces “${summary}”, which failed. It is marked New in Proposals.`,
        kind: 'success',
      }
    case 'no_fix':
      return { title: `The Director could not fix “${summary}”`, body: 'It says why in the conversation.', kind: 'warn' }
    case 'needs_you':
      return { title: `“${summary}” needs you`, body: `The Director did not fix it: ${stage.reason}.`, kind: 'error' }
  }
}
