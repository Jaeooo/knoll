//! Decides from the trend of daily values whether something got worse. Dates are numbers that grow by 1 a day.
use serde::Serialize;

#[derive(Clone, Copy)]
pub enum Rule {
    /// Bad if it rises by at least this ratio over usual.
    Higher(f64),
    /// Bad if it falls by at least this ratio below usual.
    Lower(f64),
    /// Bad if it rises by at least this amount over usual. Used for temperature, where 0 has no special meaning.
    Above(f64),
    /// Bad if the last 7 days total at least 3 and at least twice a usual week.
    Count,
    /// Only shown, not judged.
    Show,
}

#[derive(Serialize, Default, Debug, PartialEq)]
pub struct Verdict {
    /// "bad", "good", "waiting" (still collecting a baseline), "none" (not judged)
    pub state: &'static str,
    /// Medians of the last 7 days and of the time before. For Count, totals per week.
    pub recent: Option<f64>,
    pub usual: Option<f64>,
    /// The first day it got worse
    pub since: Option<i64>,
    /// How many more days are needed to judge
    pub need: usize,
}

const RECENT: i64 = 7;
const BEFORE: i64 = 30;
const FIRST: usize = 14;
const MIN_RECENT: usize = 3;
const MIN_USUAL: usize = 7;

/// `days` is in date order.
pub fn judge(rule: Rule, days: &[(i64, f64)], today: i64) -> Verdict {
    let split = days.partition_point(|d| d.0 <= today - RECENT);
    let (before, recent) = days.split_at(split);
    let usual: Vec<f64> = before.iter().filter(|d| d.0 > today - RECENT - BEFORE).map(|d| d.1).collect();
    let values = |days: &[(i64, f64)]| days.iter().map(|d| d.1).collect::<Vec<_>>();
    if let Rule::Count = rule {
        let (sum, total): (f64, f64) = (recent.iter().map(|d| d.1).sum(), usual.iter().sum());
        let weekly = total / usual.len().max(1) as f64 * RECENT as f64;
        let need = MIN_USUAL.saturating_sub(usual.len());
        let bad = need == 0 && sum >= 3.0 && sum >= weekly * 2.0;
        let since = recent.iter().find(|d| d.1 > 0.0 && bad).map(|d| d.0);
        let state = if need > 0 { "waiting" } else if bad { "bad" } else { "good" };
        return Verdict { state, recent: Some(sum), usual: (need == 0).then_some(weekly), since, need };
    }
    let (now, normal) = (median(&values(recent)), median(&usual));
    if let Rule::Show = rule {
        return Verdict { state: "none", recent: now, usual: normal, ..Default::default() };
    }
    let need = MIN_RECENT.saturating_sub(recent.len()) + MIN_USUAL.saturating_sub(usual.len());
    let (Some(now), Some(normal), 0) = (now, normal, need) else {
        return Verdict { state: "waiting", recent: now, usual: normal, need, ..Default::default() };
    };
    // A decline slower than a month does not show against the previous 30 days, so compare with the first 2 weeks too.
    let start = values(&before[..before.len().min(FIRST)]);
    let start = median(&start).filter(|_| before.len() >= FIRST && before[FIRST - 1].0 <= today - RECENT - BEFORE);
    let worse = |value: f64, usual: f64| match rule {
        Rule::Higher(rate) => value >= usual * (1.0 + rate) && value > usual,
        Rule::Lower(rate) => value <= usual * (1.0 - rate) && value < usual,
        Rule::Above(amount) => value >= usual + amount,
        Rule::Count | Rule::Show => false,
    };
    let usual = [Some(normal), start].into_iter().flatten().find(|u| worse(now, *u) && recent[recent.len() - MIN_RECENT..].iter().all(|d| worse(d.1, *u)));
    let since = usual.and_then(|u| days.iter().rev().take_while(|d| worse(d.1, u)).last()).map(|d| d.0);
    Verdict { state: if usual.is_some() { "bad" } else { "good" }, recent: Some(now), usual: Some(usual.unwrap_or(normal)), since, need: 0 }
}

pub fn median(values: &[f64]) -> Option<f64> {
    percentile(values, 0.5)
}

pub fn percentile(values: &[f64], at: f64) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(((sorted.len().max(1) - 1) as f64 * at).round() as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(range: std::ops::RangeInclusive<i64>, value: impl Fn(i64) -> f64) -> Vec<(i64, f64)> {
        range.map(|d| (d, value(d))).collect()
    }

    #[test]
    fn sudden_change_is_bad_from_its_first_day() {
        let slow = judge(Rule::Lower(0.1), &days(60..=100, |d| if d >= 96 { 80.0 } else { 100.0 }), 100);
        assert_eq!((slow.state, slow.since, slow.usual), ("bad", Some(96), Some(100.0)));
        assert_eq!(judge(Rule::Higher(0.2), &days(60..=100, |d| if d >= 96 { 130.0 } else { 100.0 }), 100).state, "bad");
    }

    #[test]
    fn short_or_small_changes_are_not_bad() {
        let rule = Rule::Higher(0.2);
        assert_eq!(judge(rule, &days(60..=100, |d| if d >= 99 { 200.0 } else { 100.0 }), 100).state, "good");
        assert_eq!(judge(rule, &days(60..=100, |d| if d >= 90 { 110.0 } else { 100.0 }), 100).state, "good");
        // Got worse and then recovered
        assert_eq!(judge(rule, &days(60..=100, |d| if (94..=99).contains(&d) { 200.0 } else { 100.0 }), 100).state, "good");
        assert_eq!(judge(rule, &days(60..=100, |_| 0.0), 100).state, "good");
    }

    #[test]
    fn slow_drift_is_compared_with_the_first_two_weeks() {
        let drift = judge(Rule::Above(10.0), &days(1..=200, |d| 60.0 + d as f64 * 0.1), 200);
        assert_eq!(drift.state, "bad");
        assert!(drift.usual.unwrap() < 62.0);
    }

    #[test]
    fn waits_for_enough_days() {
        let early = judge(Rule::Higher(0.2), &days(98..=100, |_| 1.0), 100);
        assert_eq!((early.state, early.need), ("waiting", 7));
        assert_eq!(judge(Rule::Higher(0.2), &[], 100).need, 10);
    }

    #[test]
    fn counts_compare_weekly_sums() {
        let quiet = |d: i64| if d % 7 == 0 { 1.0 } else { 0.0 };
        assert_eq!(judge(Rule::Count, &days(60..=100, quiet), 100).state, "good");
        let many = judge(Rule::Count, &days(60..=100, |d| if d >= 98 { 2.0 } else { quiet(d) }), 100);
        assert_eq!((many.state, many.recent, many.since), ("bad", Some(6.0), Some(98)));
    }
}
