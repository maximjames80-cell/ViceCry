//! Live frame metrics from the run log, for the Play page's readings.
//!
//! The layer reports its frame pacing twice: once a second, a plain line —
//! `60.0 fps, 16.7 ms/frame (13.1 ms preparing)` — and, every few seconds,
//! its own windows report — `times between presents over 301 frames: median
//! 16.6, longest 95.0; total interval 5000000 us`. The windows report is the
//! accurate one: it counts every present in its window. The one-second line
//! that arrives right after it counts frames the report already covered —
//! the matching window — so it is skipped, and the report's readings stand
//! until the next report or a later one-second line of its own replaces
//! them. A report whose window is absurd (no frames, no interval, longer
//! than ten minutes) changes nothing; an old runtime's report, which names
//! no interval, only clears the matching-window mark so the next one-second
//! line is read again.

/// The windows report, with the window's frame count and total interval.
const REPORT =
  /times between presents over (\d+) frames:.*?total interval (\d+) us/
/// The head every windows report shares, new runtime or old.
const REPORT_HEAD = /times between presents over (\d+) frames/
/// The one-second line.
const LAST_SECOND = /(\d+(?:\.\d+)?) fps, (\d+(?:\.\d+)?) ms\/frame/
/// The longest window a report may name: ten minutes. Longer is a stalled
/// run or a pathological reading, not a frame-rate measurement.
const REPORT_WINDOW_MAX_US = 600_000_000
/// A one-second line within this long after a windows-report describes a
/// window the report already counted.
const MATCHING_WINDOW_MS = 1000

/// When the last windows report was accepted (`Date.now()`, in ms); `0` when
/// the line before named no window of ours.
let lastReportAtMs = 0

export interface FrameMetrics {
  startedAt: number | null
  fps: number | null
  frameMs: number | null
}

/// Folds one log line into the session's readings. `true` when the line
/// changed `stats.fps` or `stats.frameMs`.
export function updateFrameMetrics(stats: FrameMetrics, line: string): boolean {
  if (REPORT_HEAD.test(line)) {
    lastReportAtMs = 0
    const report = REPORT.exec(line)
    if (!report) return false
    const count = Number(report[1])
    const totalUs = Number(report[2])
    if (!count || !totalUs || totalUs > REPORT_WINDOW_MAX_US) return false
    stats.fps = (count * 1_000_000) / totalUs
    stats.frameMs = totalUs / (count * 1000)
    lastReportAtMs = Date.now()
    return true
  }
  const second = LAST_SECOND.exec(line)
  if (!second) return false
  // The one-second line right after a windows-report counts frames the
  // report already covered: the report's readings stand.
  if (lastReportAtMs && Date.now() - lastReportAtMs < MATCHING_WINDOW_MS) return false
  stats.fps = Number(second[1])
  stats.frameMs = Number(second[2])
  return true
}
