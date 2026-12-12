//! When an issue archived "until escalating" escalates: more events in the
//! current hour than its forecast allows for today. Written from the
//! behaviour of Sentry's escalating issues (`issues/escalating/`).

use chrono::{DateTime, Datelike, NaiveDate, Utc};

/// Days a forecast covers, from the day it was made.
pub const FORECAST_DAYS: usize = 14;

/// The forecast of an issue with no events in the week before it was
/// archived: ten an hour.
pub const ONE_EVENT_FORECAST: [u64; FORECAST_DAYS] = [10; FORECAST_DAYS];

/// The hourly limit for each of the 14 days from `start`, from the issue's
/// event counts over the week before: one `(hour, count)` per hour that had
/// events.
pub fn forecast(hours: &[(DateTime<Utc>, u64)], start: DateTime<Utc>) -> Vec<u64> {
    let Some(max) = hours.iter().map(|(_, c)| *c).max() else {
        return ONE_EVENT_FORECAST.to_vec();
    };
    // Under a week of busy hours the issue's pattern is still forming.
    if hours.len() < 7 * 24 {
        return vec![max * 10; FORECAST_DAYS];
    }
    let counts: Vec<f64> = hours.iter().map(|(_, c)| *c as f64).collect();
    let n = counts.len() as f64;
    let mean = counts.iter().sum::<f64>() / n;
    let std_dev = (counts.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    // A bursty issue (high variation) earns a smaller multiple of its peak.
    let burst = (5.0 * (-0.65 * std_dev / mean).exp()).clamp(2.0, 5.0);
    let peak_limit = max as f64 * burst;
    // Five standard deviations over the mean, as a multiple kept in [5, 8].
    let baseline = ((mean + 5.0 * std_dev) / mean).clamp(5.0, 8.0) * mean;
    (0..FORECAST_DAYS as i64)
        .map(|day| {
            let weekday = (start + chrono::Duration::days(day)).weekday();
            let (sum, weights) = hours.iter().fold((0.0, 0.0), |(s, w), (at, c)| {
                let weight = if at.weekday() == weekday { 2.0 } else { 1.0 };
                (s + *c as f64 * weight, w + weight)
            });
            peak_limit.max(sum / weights + baseline) as u64
        })
        .collect()
}

/// Today's limit in a forecast made on `made`; past its last day, the last.
pub fn todays_limit(forecast: &[u64], made: NaiveDate, today: NaiveDate) -> Option<u64> {
    let day = usize::try_from((today - made).num_days()).unwrap_or(0);
    forecast.get(day).or(forecast.last()).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    /// A Tuesday.
    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }

    fn week(count: impl Fn(i64) -> u64) -> Vec<(DateTime<Utc>, u64)> {
        (0..168)
            .map(|h| (t0() + Duration::hours(h), count(h)))
            .collect()
    }

    #[test]
    fn an_issue_with_no_events_allows_ten_an_hour() {
        assert_eq!(forecast(&[], t0()), ONE_EVENT_FORECAST);
    }

    /// Under a week of hours with events, the issue may grow tenfold over
    /// its busiest hour.
    #[test]
    fn a_young_issue_allows_ten_times_its_busiest_hour() {
        let hours = [(t0(), 3), (t0() + Duration::hours(5), 7)];
        assert_eq!(forecast(&hours, t0()), vec![70; FORECAST_DAYS]);
    }

    #[test]
    fn a_steady_issue_allows_its_rate_plus_five_times_it() {
        let start = t0() + Duration::days(7);
        assert_eq!(forecast(&week(|_| 4), start), vec![24; FORECAST_DAYS]);
    }

    /// Hours on the same weekday as the forecast day weigh double.
    #[test]
    fn the_same_weekday_counts_twice() {
        let start = t0() + Duration::days(7);
        let hours = week(|h| if h < 24 { 10 } else { 1 });
        assert_eq!(
            forecast(&hours, start),
            vec![21, 20, 20, 20, 20, 20, 20, 21, 20, 20, 20, 20, 20, 20]
        );
    }

    #[test]
    fn todays_limit_is_the_days_entry_then_the_last() {
        let made = t0().date_naive();
        let f: Vec<u64> = (1..=14).collect();
        assert_eq!(todays_limit(&f, made, made), Some(1));
        assert_eq!(todays_limit(&f, made, made + Duration::days(3)), Some(4));
        assert_eq!(todays_limit(&f, made, made + Duration::days(30)), Some(14));
        assert_eq!(todays_limit(&[], made, made), None);
    }
}
