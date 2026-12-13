export const EVENTS_DRAWN: readonly string[] = [
  'file_offer',
  'context_compacted',
  'user_msg',
  'model_turn',
  'tool_call',
  'tool_result',
  'call_notice',
  'error',
  'hook_fired',
  'session_start',
  'resource_limit_hit',
]

export const EVENTS_NOT_DRAWN: readonly string[] = [
  'platform_file_kept',
  'project_folder_accepted',
  'auxiliary_spend',
  'model_request',
  'session_state_change',
  'session_end',
  'plan_toggle',
  'context_toggle',
  'model_change',
  'model_fallback',
  'model_chain_exhausted',
  'tool_budget_exceeded',
  'perm_request',
  'perm_grant',
  'private_network_approval',
  'grant_revoked',
  'mode_change',
  'gate_change',
  'lock_engaged',
  'recovery_unlocked',
  'retry_exhausted',
  'fragment_fired',
  'lock_released',
  'unlock_override',
  'mode_conflict_prompt',
  'mode_resolution',
  'plan_review_requested',
  'plan_approved',
  'plan_rejected',
  'memory_loaded',
  'memory_accessed',
  'context_pruned',
  'stub_retrieved',
  'pin',
  'unpin',
  'skill_invoked',
  'skill_auto_loaded',
  'skill_spawn',
  'skill_loaded',
  'subagent_spawn',
  'agent_message',
  'model_retry',
  'agent_message_not_delivered',
  'task_assigned',
  'task_completed',
  'canary_report',
  'canary_alert',
  'canary_complete',
  'canary_killed',
  'file_restored',
  'mcp_tool_added',
  'mcp_resource_updated',
  'mcp_relay',
  'mcp_relay_depth_exceeded',
  'mcp_relay_sampling',
  'mcp_relay_canceled',
  'mcp_sampling_served',
  'mcp_elicitation',
  'mcp_progress',
  'mcp_log',
  'catastrophic_override',
  'record_exported',
  'metric_reported',
]

export const FRAMES: readonly string[] = [
  'attached',
  'backup.notice',
  'closed',
  'daemon.restart',
  'device.seen',
  'error',
  'event',
  'notice',
  'output',
  'terminal.preamble',
  'perm.request',
  'perm.resolved',
  'project.changed',
  'reminder',
  'reply',
  'said',
  'text.delta',
  'session.changed',
  'sessions.changed',
  'settings.changed',
  'state',
  'store.changed',
  'update.available',
]

const EVENTS_KNOWN = new Set([...EVENTS_DRAWN, ...EVENTS_NOT_DRAWN])
const FRAMES_KNOWN = new Set(FRAMES)

export function knowsEvent(type: string): boolean {
  return EVENTS_KNOWN.has(type)
}

export function knowsFrame(type: string): boolean {
  return FRAMES_KNOWN.has(type)
}

export function unknownEvent(type: string, session: string): string {
  return (
    `The \`${type}\` event has no view here. Reload if the daemon was upgraded; full event: \`resolute log ${session}\`.`
  )
}

export function unknownFrame(type: string): string {
  return (
    `The daemon sent a \`${type}\` message this page does not know. Reload if the daemon was upgraded.`
  )
}

export function notShown(what: string, session: string): string {
  return `${what} Not shown here; full record: \`resolute log ${session}\`.`
}
