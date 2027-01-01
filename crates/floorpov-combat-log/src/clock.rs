#[derive(Debug, Clone, Copy)]
pub struct LogTimestamp {
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub fractional_seconds: f64,
}

impl LogTimestamp {
    pub fn parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split_whitespace().collect();
        if parts.len() < 2 {
            return None;
        }

        let date_part = parts[0];
        let time_part = parts[1];

        let date_parts: Vec<&str> = date_part.split('/').collect();
        if date_parts.len() != 2 && date_parts.len() != 3 {
            return None;
        }

        let month: u32 = date_parts[0].parse().ok()?;
        let day: u32 = date_parts[1].parse().ok()?;

        // Archon and some log exporters append a timezone (`25.067-3`, `25.067+00:00`).
        let time_part = strip_log_timezone_suffix(time_part);
        let time_parts: Vec<&str> = time_part.split(':').collect();
        if time_parts.len() != 3 {
            return None;
        }

        let hour: u32 = time_parts[0].parse().ok()?;
        let minute: u32 = time_parts[1].parse().ok()?;

        let second_and_millis = time_parts[2];
        let (second, fractional) = if let Some((sec, frac_str)) = second_and_millis.split_once('.')
        {
            let sec_val: u32 = sec.parse().ok()?;
            if frac_str.is_empty() {
                (sec_val, 0.0)
            } else {
                let frac_val: f64 = format!("0.{frac_str}").parse().ok()?;
                (sec_val, frac_val)
            }
        } else {
            (second_and_millis.parse().ok()?, 0.0)
        };

        Some(LogTimestamp {
            month,
            day,
            hour,
            minute,
            second,
            fractional_seconds: fractional,
        })
    }

    pub fn to_seconds_since_midnight(self) -> f64 {
        (self.hour as f64) * 3600.0
            + (self.minute as f64) * 60.0
            + (self.second as f64)
            + self.fractional_seconds
    }
}

pub fn log_clock_origin_seconds(time_seconds: f64, elapsed_seconds: f64) -> f64 {
    (time_seconds - elapsed_seconds).rem_euclid(86_400.0)
}

/// The shortest signed offset, including a possible midnight rollover.
pub fn log_clock_diff_seconds(origin_seconds: f64, current_seconds: f64) -> f64 {
    let mut diff = current_seconds - origin_seconds;
    if diff > 43_200.0 {
        diff -= 86_400.0;
    } else if diff < -43_200.0 {
        diff += 86_400.0;
    }

    diff
}

fn strip_log_timezone_suffix(value: &str) -> &str {
    let without_z = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix('z'))
        .unwrap_or(value);

    match without_z.find(['+', '-']) {
        Some(index) => &without_z[..index],
        None => without_z,
    }
}
