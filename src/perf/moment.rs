//! 특이점: 몇 분 동안 평소의 나쁜 때보다도 더 나빴던 순간. 며칠에 걸친 저하는 judge가 본다.
use super::sample::{COLUMNS, CPU, Sample};

/// 살펴볼 항목. 모두 COLUMNS에 있는 이름이다.
pub const WATCHED: [&str; 4] = ["clock", "disk_ms", "commit_pct", "gpu_temp"];
/// 사용자가 직접 남긴 순간의 종류
pub const MARKED: &str = "mark";
/// 앞뒤로 함께 남기는 시간(초). 이보다 가까운 것은 하나로 묶는다.
pub const AROUND: i64 = 900;
/// 평소를 알기까지 필요한 날 수
pub const LEARN: usize = 7;

const LONG_ENOUGH: usize = 3;
/// 1분 값 사이가 이보다 벌어지면 이어진 것으로 보지 않는다.
const BREAK: i64 = 150;

#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    pub at: i64,
    pub until: i64,
    pub kind: &'static str,
    pub value: f64,
    pub usual: f64,
}

/// 살펴볼 값. 클럭은 CPU가 바쁠 때만 뜻이 있다.
pub fn value(sample: &Sample, watched: usize) -> Option<f64> {
    if WATCHED[watched] == "clock" && sample[CPU].is_none_or(|c| c < 70.0) {
        return None;
    }
    sample[COLUMNS.iter().position(|c| *c == WATCHED[watched])?]
}

/// 넘은 정도. 1보다 크면 나쁘다. `usual`은 평소 하루의 가장 나쁜 1% 지점이다.
/// 평소보다 나쁘기만 해서는 잡지 않고, 느낄 만한 최소선도 함께 본다. 최소선은 써 보며 고칠 초안이다.
fn over(watched: usize, value: f64, usual: f64) -> f64 {
    match WATCHED[watched] {
        "clock" => usual * 0.85 / value.max(1.0),
        "disk_ms" => value / (usual * 1.5).max(20.0),
        "commit_pct" => value / (usual + 5.0).max(90.0),
        _ => value / (usual + 5.0).max(80.0),
    }
}

/// `samples`는 시간순이다. 평소 값을 모르는 항목은 보지 않는다.
pub fn find(samples: &[(i64, Sample)], usual: &[Option<f64>; WATCHED.len()]) -> Vec<Moment> {
    let worst = |sample: &Sample| {
        (0..WATCHED.len())
            .filter_map(|n| {
                let (value, usual) = (value(sample, n)?, usual[n]?);
                Some((over(n, value, usual), n, value, usual))
            })
            .filter(|w| w.0 > 1.0)
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let mut found: Vec<(f64, Moment)> = vec![];
    let bad: Vec<_> = samples.iter().enumerate().filter_map(|(n, (at, s))| worst(s).map(|w| (n, *at, w))).collect();
    for run in bad.chunk_by(|a, b| b.0 == a.0 + 1 && b.1 - a.1 <= BREAK).filter(|r| r.len() >= LONG_ENOUGH) {
        let (over, n, value, usual) = run.iter().map(|b| b.2).max_by(|a, b| a.0.total_cmp(&b.0)).expect("빈 묶음은 없다");
        let mut next = Moment { at: run[0].1, until: run[run.len() - 1].1, kind: WATCHED[n], value, usual };
        match found.last_mut() {
            Some((before, last)) if next.at - last.until <= AROUND => {
                if over > *before {
                    next.at = last.at;
                    (*before, *last) = (over, next);
                } else {
                    last.until = next.until;
                }
            }
            _ => found.push((over, next)),
        }
    }
    found.into_iter().map(|(_, m)| m).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::sample::CLOCK;

    const USUAL: [Option<f64>; 4] = [Some(100.0), Some(4.0), Some(70.0), Some(70.0)];

    /// 1분마다의 디스크 응답 시간. 나머지 값은 평소와 같다.
    fn minutes(disk: &[f64]) -> Vec<(i64, Sample)> {
        disk.iter().enumerate().map(|(n, ms)| (n as i64 * 60, std::array::from_fn(|c| Some(match COLUMNS[c] { "disk_ms" => *ms, "clock" => 110.0, _ => 50.0 })))).collect()
    }

    #[test]
    fn only_lasting_and_noticeable_trouble_counts() {
        assert_eq!(find(&minutes(&[1.0, 90.0, 90.0, 1.0, 90.0, 1.0]), &USUAL), []);
        // 평소의 세 배여도 최소선 아래이다.
        assert_eq!(find(&minutes(&[12.0; 9]), &USUAL), []);
        // 느린 디스크에서는 30ms가 평소이다.
        assert_eq!(find(&minutes(&[30.0; 9]), &[None, Some(28.0), None, None]), []);
        assert_eq!(find(&minutes(&[90.0; 9]), &[None; 4]), []);
        assert_eq!(find(&minutes(&[1.0, 40.0, 90.0, 40.0, 1.0]), &USUAL), [Moment { at: 60, until: 180, kind: "disk_ms", value: 90.0, usual: 4.0 }]);
    }

    #[test]
    fn close_trouble_is_one_moment() {
        let mut disk = [1.0; 60];
        for n in [5, 6, 7, 15, 16, 17, 50, 51, 52] {
            disk[n] = 30.0 + n as f64;
        }
        let found = find(&minutes(&disk), &USUAL);
        assert_eq!(found.iter().map(|m| (m.at / 60, m.until / 60, m.value)).collect::<Vec<_>>(), [(5, 17, 47.0), (50, 52, 82.0)]);
    }

    #[test]
    fn low_clock_matters_only_under_load() {
        let mut samples = minutes(&[1.0; 5]);
        samples.iter_mut().for_each(|s| s.1[CLOCK] = Some(60.0));
        assert_eq!(find(&samples, &USUAL), []);
        samples.iter_mut().for_each(|s| s.1[CPU] = Some(95.0));
        assert_eq!(find(&samples, &USUAL)[0].kind, "clock");
    }
}
