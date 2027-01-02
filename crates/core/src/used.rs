//! How much sessions have used, as what it would have cost at the API's prices. They run on a subscription, so nobody pays
//! this. It is the one figure that weighs models and kinds of tokens together.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Dollars, in millionths, so that sums are exact.
pub fn millionths(dollars: &Value) -> Option<u64> {
    let d = dollars.as_f64().filter(|d| *d >= 0.0)?;
    Some((d * 1e6).round() as u64)
}

/// In words that don't make it look like a bill, since sessions run on a subscription. Nothing for nothing.
pub fn worth(millionths: u64) -> String {
    let cents = (millionths + 5_000) / 10_000;
    let (dollars, cents) = (cents / 100, cents % 100);
    match millionths {
        0 => String::new(),
        1..5_000 => "worth less than $0.01 at API prices".into(),
        _ => format!("worth ${dollars}.{cents:02} at API prices"),
    }
}

/// In millionths of a dollar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Used {
    pub total: u64,
    /// The last day with any, such as `2027-01-01` in the PC's time zone, and how much it was.
    pub day: String,
    pub that_day: u64,
}

impl Used {
    pub fn is_nothing(&self) -> bool {
        self.total == 0
    }

    /// Only for the last day with any, or a later one.
    pub fn on(&self, day: &str) -> u64 {
        if self.day == day { self.that_day } else { 0 }
    }

    pub fn add(&mut self, other: &Used) {
        self.total += other.total;
        if other.day > self.day {
            (self.day, self.that_day) = (other.day.clone(), 0);
        }
        if other.day == self.day {
            self.that_day += other.that_day;
        }
    }
}

impl<'a> FromIterator<&'a Used> for Used {
    fn from_iter<T: IntoIterator<Item = &'a Used>>(all: T) -> Self {
        let mut sum = Used::default();
        all.into_iter().for_each(|u| sum.add(u));
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_last_day_is_kept_apart() {
        let used = |total, day: &str, that_day| Used {
            total,
            day: day.into(),
            that_day,
        };
        let (old, new) = (used(10, "2026-12-31", 4), used(5, "2027-01-01", 3));
        for all in [[&old, &new, &new], [&new, &old, &new]] {
            let sum: Used = all.into_iter().collect();
            assert_eq!(sum, used(20, "2027-01-01", 6));
            assert_eq!((sum.on("2027-01-01"), sum.on("2027-01-02")), (6, 0));
        }
        assert!(
            [&Used::default()]
                .into_iter()
                .collect::<Used>()
                .is_nothing()
        );
    }

    #[test]
    fn dollars_become_whole_numbers() {
        assert_eq!(millionths(&json!(0.00993668)), Some(9937));
        assert_eq!(millionths(&json!(0)), Some(0));
        assert_eq!(millionths(&json!(null)), None);
    }
}
