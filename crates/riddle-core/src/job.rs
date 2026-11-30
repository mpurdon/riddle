//! Durable jobs, priority classes and the Task Centre (§54–§55).

use crate::dig::DigStatus;
use crate::ids::{DigId, JobId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Highest first. Lower classes yield under back-pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Priority {
    Interactive,
    Incoming,
    CatchUp,
    Projection,
    Backfill,
    Experiment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobKind {
    InitialSync,
    CatchUp,
    IncrementalSync,
    /// Older mail than the first sync's window, fetched after it in bounded
    /// runs until the mailbox start or the Dig's `history_days`. Never a
    /// catch-up: an account with its recent mail sorted is caught up while
    /// its history fills (§53).
    HistoryBackfill,
    Sift,
    HistoricalSift,
    SignalBackfill,
    MeshSimulation,
    Projection,
    Expedition,
    Embeddings,
    BulkAction,
    Replay,
    ShadowEvaluation,
    TemporalSift,
    Maintenance,
    /// One draft's send at its `send_at`: the undo-send delay or a send
    /// later (DAILY_DRIVER_PLAN §8). Durable, so a send due while Riddle
    /// was closed goes on the next launch.
    SendScheduled,
}

impl JobKind {
    pub fn default_priority(self) -> Priority {
        match self {
            JobKind::BulkAction | JobKind::MeshSimulation | JobKind::SendScheduled => {
                Priority::Interactive
            }
            JobKind::Sift | JobKind::IncrementalSync | JobKind::TemporalSift => Priority::Incoming,
            JobKind::CatchUp | JobKind::InitialSync => Priority::CatchUp,
            JobKind::Projection => Priority::Projection,
            JobKind::HistoryBackfill
            | JobKind::HistoricalSift
            | JobKind::SignalBackfill
            | JobKind::Embeddings
            | JobKind::Maintenance
            | JobKind::Expedition => Priority::Backfill,
            JobKind::Replay | JobKind::ShadowEvaluation => Priority::Experiment,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            JobKind::InitialSync => "initial_sync",
            JobKind::CatchUp => "catch_up",
            JobKind::IncrementalSync => "incremental_sync",
            JobKind::HistoryBackfill => "history_backfill",
            JobKind::Sift => "sift",
            JobKind::HistoricalSift => "historical_sift",
            JobKind::SignalBackfill => "signal_backfill",
            JobKind::MeshSimulation => "mesh_simulation",
            JobKind::Projection => "projection",
            JobKind::Expedition => "expedition",
            JobKind::Embeddings => "embeddings",
            JobKind::BulkAction => "bulk_action",
            JobKind::Replay => "replay",
            JobKind::ShadowEvaluation => "shadow_evaluation",
            JobKind::TemporalSift => "temporal_sift",
            JobKind::Maintenance => "maintenance",
            JobKind::SendScheduled => "send_scheduled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
pub enum JobStatus {
    Queued,
    Running,
    /// Paused with the reason shown in the Task Centre: sleep, offline, budget, rate limit, fault.
    Paused {
        reason: String,
    },
    Completed,
    Failed {
        error: String,
    },
    Cancelled,
}

impl JobStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobStatus::Completed | JobStatus::Failed { .. } | JobStatus::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Progress {
    pub done: u64,
    /// `None` when the total is unknown; the UI shows an indeterminate bar.
    pub total: Option<u64>,
    pub unit: String,
    /// The named step in progress, e.g. "Fetching headers".
    pub step: String,
    pub eta_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Job {
    pub id: JobId,
    pub kind: JobKind,
    pub priority: Priority,
    pub status: JobStatus,
    pub dig_id: Option<DigId>,
    pub label: String,
    pub progress: Progress,
    /// Resume data; opaque to everyone but the job's runner.
    #[ts(type = "unknown")]
    pub checkpoint: serde_json::Value,
    pub cancellable: bool,
    pub attempts: u32,
    /// Not before this time: a scheduled send waits in the queue until it
    /// is due, visible in the Task Centre with its time. `None` runs when
    /// the scheduler reaches it.
    #[serde(default)]
    #[ts(optional)]
    pub due_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum OverallStatus {
    CaughtUp,
    CatchingUp,
    Degraded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DigStatusRow {
    pub dig_id: DigId,
    pub name: String,
    pub status: DigStatus,
}

/// The Task Centre snapshot (§55), a product surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TaskCentre {
    pub overall: OverallStatus,
    pub digs: Vec<DigStatusRow>,
    pub jobs: Vec<Job>,
    /// The persistence gate fault flag (§11), when set.
    pub store_fault: Option<String>,
    /// The judge's breaker and last calls; `None` with no judge configured.
    #[serde(default)]
    pub judge: Option<crate::traits::ServiceHealth>,
    /// The LLM client's breaker and last calls; `None` with no LLM.
    #[serde(default)]
    pub llm: Option<crate::traits::ServiceHealth>,
    pub as_of: DateTime<Utc>,
    /// What the core is still doing before it can answer (resolving the
    /// judge key, say); `None` once booted. The first seconds read as
    /// "Connecting…" from a failed read (19 Oct 2026).
    #[serde(default)]
    #[ts(optional)]
    pub booting: Option<String>,
    /// Why the core did not start, when boot failed; the first seconds
    /// otherwise read as "Starting" for ever (19 Oct 2026).
    #[serde(default)]
    #[ts(optional)]
    pub boot_error: Option<String>,
    /// The poll cadence the sync loop is in and when a sync last heard
    /// from the provider ("Idle, checking every 5 min · heard 2 min ago";
    /// DAILY_DRIVER_PLAN §9). `None` before the loop has run.
    #[serde(default)]
    #[ts(optional)]
    pub polling: Option<PollingStatus>,
}

/// The adaptive poll cadence as the Task Centre shows it (§9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PollingStatus {
    /// `active`, `away`, `idle`, `quiet_hours` or `manual`.
    pub state: String,
    /// Seconds between polls; `None` while nothing polls on its own.
    pub every_seconds: Option<u32>,
    /// When a sync last got an answer from the provider.
    pub heard_at: Option<DateTime<Utc>>,
}
