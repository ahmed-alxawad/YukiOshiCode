//! Tests of the quota budget: when a job may start, how often the quota is read, and when the
//! user is warned.

use crate::budget::{Admission, admit, check_every, warning_due, warning_level};
use crate::rules;

#[test]
fn a_job_starts_when_the_quota_is_far_above_the_reserve() {
    assert_eq!(admit(Some(80.0), 10.0, 0), Admission::Start);
}

#[test]
fn running_jobs_count_before_a_new_one_starts() {
    // 30 left, reserve 10: 20 points to spend. Three running jobs use 15, so a fourth may use
    // the last 5. A fifth would take the quota below the reserve.
    assert_eq!(admit(Some(30.0), 10.0, 3), Admission::Start);
    match admit(Some(30.0), 10.0, 4) {
        Admission::Queue(reason) => assert!(reason.contains("reserve"), "{reason}"),
        other => panic!("expected a queue, got {other:?}"),
    }
}

#[test]
fn no_job_starts_at_or_below_the_reserve() {
    assert!(matches!(admit(Some(10.0), 10.0, 0), Admission::Hold(_)));
    assert!(matches!(admit(Some(9.0), 10.0, 0), Admission::Hold(_)));
}

#[test]
fn an_unknown_quota_runs_only_a_few_jobs() {
    assert_eq!(admit(None, 10.0, 0), Admission::Start);
    assert_eq!(admit(None, 10.0, rules::UNKNOWN_JOBS - 1), Admission::Start);
    match admit(None, 10.0, rules::UNKNOWN_JOBS) {
        Admission::Queue(reason) => assert!(reason.contains("unknown"), "{reason}"),
        other => panic!("expected a queue, got {other:?}"),
    }
}

#[test]
fn the_quota_is_read_more_often_when_many_jobs_run_or_little_is_left() {
    assert_eq!(check_every(Some(80.0), 0), rules::CHECK_IDLE);
    assert_eq!(check_every(Some(80.0), 3), rules::CHECK_BUSY);
    assert_eq!(check_every(Some(20.0), 1), rules::CHECK_LOW);
    assert_eq!(check_every(Some(20.0), 3), rules::CHECK_LOW_BUSY);
    assert_eq!(check_every(None, 3), rules::CHECK_BUSY);
}

#[test]
fn warning_levels_are_the_lowest_threshold_still_reached() {
    assert_eq!(warning_level(30.0), None);
    assert_eq!(warning_level(25.0), Some(25.0));
    assert_eq!(warning_level(10.0), Some(10.0));
    assert_eq!(warning_level(9.0), Some(10.0));
    assert_eq!(warning_level(5.0), Some(5.0));
    assert_eq!(warning_level(0.0), Some(5.0));
}

#[test]
fn each_warning_level_is_sent_once_as_the_quota_falls() {
    let mut previous = None;
    let mut sent = Vec::new();
    for left in [30.0, 26.0, 24.0, 20.0, 12.0, 9.0, 9.5, 7.0, 4.0, 3.0] {
        if let Some(level) = warning_due(previous, left) {
            sent.push(level);
        }
        previous = warning_level(left);
    }
    assert_eq!(sent, vec![25.0, 10.0, 5.0]);
}

#[test]
fn a_fall_past_several_levels_sends_only_the_lowest() {
    assert_eq!(warning_due(None, 4.0), Some(5.0));
}

#[test]
fn a_warning_can_come_again_after_the_quota_has_recovered() {
    assert_eq!(warning_due(Some(5.0), 40.0), None);
    assert_eq!(warning_due(Some(25.0), 4.0), Some(5.0));
}
