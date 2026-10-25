use chrono::Duration;

/// Delay before the next sheet attempt after `retry_count` failures.
///
/// First failure waits 30 seconds, the second waits 2 minutes, and every
/// failure after that waits 10 minutes. The queue is never exhausted.
pub fn delay_for_retry_count(retry_count: u32) -> Duration {
    match retry_count {
        0 => Duration::zero(),
        1 => Duration::seconds(30),
        2 => Duration::seconds(2 * 60),
        _ => Duration::seconds(10 * 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_thirty_seconds_then_two_minutes_then_ten() {
        assert_eq!(delay_for_retry_count(0).num_seconds(), 0);
        assert_eq!(delay_for_retry_count(1).num_seconds(), 30);
        assert_eq!(delay_for_retry_count(2).num_seconds(), 120);
        assert_eq!(delay_for_retry_count(3).num_seconds(), 600);
        assert_eq!(delay_for_retry_count(4).num_seconds(), 600);
        assert_eq!(delay_for_retry_count(50).num_seconds(), 600);
    }
}
