//! `project_overview_progress.py` (PRJ-04-006): % selesai kumulatif rencana dan realisasi per tanggal.

use std::collections::BTreeMap;

use frappe_core::meta::chrono::{Duration, NaiveDate};
use frappe_core::meta::serde_json::{Value, json};
use frappe_core::store::Row;

use super::{CLOSED_STATUSES, OverviewTask, date, round1};
use crate::util::text;

const STEP_DAYS: i64 = 7;
const MAX_POINTS: i64 = 60;

struct Chart<'a> {
    tasks: &'a [OverviewTask],
    today: NaiveDate,
    method: String,
    closed_project: bool,
    expected_end: Option<NaiveDate>,
    start: NaiveDate,
    end: NaiveDate,
    weights: Vec<f64>,
}

impl Chart<'_> {
    /// Completed On atau perubahan terakhir; task batal dihitung paling lambat di akhir grafik.
    fn closed_date(&self, task: &OverviewTask) -> NaiveDate {
        let closed = task.completed_date(self.today);
        if task.status == "Cancelled" {
            closed.min(self.end)
        } else {
            closed
        }
    }

    fn planned_date(&self, task: &OverviewTask) -> NaiveDate {
        task.due.or(self.expected_end).unwrap_or(self.end)
    }

    fn weighted(&self) -> impl Iterator<Item = (&OverviewTask, f64)> {
        self.tasks.iter().zip(self.weights.iter().copied())
    }

    fn percent(&self, weight: f64) -> f64 {
        let total: f64 = self.weights.iter().sum();
        if total == 0.0 {
            0.0
        } else {
            round1(weight / total * 100.0)
        }
    }

    fn planned_weight(&self, on: NaiveDate) -> f64 {
        self.weighted()
            .filter(|(t, _)| self.planned_date(t) <= on)
            .map(|(_, w)| w)
            .sum()
    }

    fn completed_weight(&self, on: NaiveDate, with_progress: bool) -> f64 {
        let done: f64 = self
            .weighted()
            .filter(|(t, _)| t.is_closed() && self.closed_date(t) <= on)
            .map(|(_, w)| w)
            .sum();
        // Task Completion hanya menghitung task selesai.
        let partial: f64 = if with_progress && self.method != "Task Completion" {
            self.weighted()
                .filter(|(t, _)| !t.is_closed())
                .map(|(t, w)| w * t.progress / 100.0)
                .sum()
        } else {
            0.0
        };
        done + partial
    }

    /// Titik berjarak sama yang menutup proyek, dengan langkah utuh di kedua ujung.
    fn axis_dates(&self) -> Vec<NaiveDate> {
        let span = (self.end - self.start).num_days();
        let steps = (span + STEP_DAYS * MAX_POINTS - 1) / (STEP_DAYS * MAX_POINTS);
        let step = STEP_DAYS * steps.max(1);
        let anchor = if !self.closed_project && self.start <= self.today && self.today <= self.end {
            self.today
        } else {
            self.start
        };
        let before = ((anchor - self.start).num_days() + step - 1) / step;
        let after = ((self.end - anchor).num_days() + step - 1) / step;
        (-before..=after)
            .map(|offset| anchor + Duration::days(offset * step))
            .collect()
    }

    /// Selisih terbesar Completed di belakang Planned, dan tanggalnya.
    fn worst_gap(&self) -> Value {
        let total: f64 = self.weights.iter().sum();
        let mut planned: BTreeMap<NaiveDate, f64> = BTreeMap::new();
        for (task, weight) in self.weighted() {
            *planned.entry(self.planned_date(task)).or_insert(0.0) += weight;
        }
        let (mut worst, mut worst_on) = (0.0, None);
        let mut planned_weight = 0.0;
        for (on, weight) in planned {
            if on > self.today {
                break;
            }
            planned_weight += weight;
            let done = self.completed_weight(on, false);
            let gap = if total == 0.0 {
                0.0
            } else {
                (planned_weight - done) / total * 100.0
            };
            if gap > worst {
                worst = gap;
                worst_on = Some(on);
            }
        }
        json!({"points": round1(worst), "date": worst_on})
    }
}

/// `PlannedVsCompleted.build`.
pub(super) fn build(project: &Row, tasks: &[OverviewTask], today: NaiveDate) -> Value {
    let method = text(project, "percent_complete_method").to_string();
    let status = text(project, "status");
    if method == "Manual" || status == "Cancelled" || tasks.iter().all(|t| t.status == "Cancelled") {
        return json!({"method": method, "points": []});
    }
    let closed_project = CLOSED_STATUSES.contains(&status);
    let expected_start = date(project, "expected_start_date");
    let expected_end = date(project, "expected_end_date");
    // Pembatalan tidak punya tanggal sendiri, jadi tidak ikut menentukan sumbu.
    let mut task_dates: Vec<NaiveDate> = tasks.iter().filter_map(|t| t.due).collect();
    task_dates.extend(tasks.iter().filter_map(|t| t.exp_start));
    let completed: Vec<NaiveDate> = tasks
        .iter()
        .filter(|t| t.status == "Completed")
        .map(|t| t.completed_date(today))
        .collect();
    task_dates.extend(&completed);

    let mut starts = expected_start.map_or_else(|| task_dates.clone(), |d| vec![d]);
    starts.extend(&completed);
    if !closed_project {
        starts.push(today);
    }
    let start = starts.into_iter().min().unwrap_or(today);
    let mut ends = task_dates;
    ends.push(start);
    ends.extend(expected_end);
    if !closed_project {
        ends.push(today);
    }
    let end = ends.into_iter().max().unwrap_or(today);

    let mut weights: Vec<f64> = tasks.iter().map(|t| t.task_weight).collect();
    if method != "Task Weight" || weights.iter().sum::<f64>() == 0.0 {
        weights = vec![1.0; tasks.len()];
    }
    let chart = Chart {
        tasks,
        today,
        method,
        closed_project,
        expected_end,
        start,
        end,
        weights,
    };
    let dated = tasks.iter().filter(|t| t.due.is_some()).count();
    let has_plan = dated * 2 >= tasks.len();
    let dates = chart.axis_dates();
    let latest = dates.iter().copied().filter(|d| *d <= today).max();
    let points: Vec<Value> = dates
        .iter()
        .map(|on| {
            let is_latest = latest == Some(*on);
            let completed = (*on <= today).then(|| {
                let through = if is_latest { today } else { *on };
                chart.percent(chart.completed_weight(through, is_latest))
            });
            let planned = has_plan.then(|| chart.percent(chart.planned_weight(*on)));
            json!({"date": on, "planned": planned, "completed": completed})
        })
        .collect();
    let today_index = (!chart.closed_project)
        .then(|| dates.iter().position(|d| *d == today))
        .flatten();
    let worst_gap = (status == "Completed" && has_plan).then(|| chart.worst_gap());
    json!({
        "method": chart.method,
        "points": points,
        "today_index": today_index,
        "has_plan": has_plan,
        "undated": tasks.len() - dated,
        "total": tasks.len(),
        "completed_without_date": tasks
            .iter()
            .filter(|t| t.status == "Completed" && t.completed_on.is_none())
            .count(),
        "worst_gap": worst_gap,
    })
}
