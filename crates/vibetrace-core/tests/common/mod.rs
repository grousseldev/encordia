//! Shared by the integration tests that need a time zone with a DST change.

use std::fmt;

use chrono::offset::LocalResult;
use chrono::{FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone};

/// A hand-written time zone with one DST change a year, like Europe/Paris in
/// 2026 (the only year it knows): UTC+1, and UTC+2 from 2026-03-29 01:00 UTC
/// to 2026-10-25 01:00 UTC. On the wall clock, 02:00 to 03:00 does not exist
/// on 2026-03-29, and 02:00 to 03:00 happens twice on 2026-10-25.
#[derive(Clone, Copy, Debug)]
pub struct TestZone;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestOffset {
    summer: bool,
}

impl TestOffset {
    fn seconds(&self) -> i32 {
        if self.summer { 7200 } else { 3600 }
    }
}

impl Offset for TestOffset {
    fn fix(&self) -> FixedOffset {
        FixedOffset::east_opt(self.seconds()).unwrap()
    }
}

impl fmt::Display for TestOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fix().fmt(f)
    }
}

pub fn wall(month: u32, day: u32, hour: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, month, day)
        .unwrap()
        .and_time(NaiveTime::from_hms_opt(hour, 0, 0).unwrap())
}

impl TimeZone for TestZone {
    type Offset = TestOffset;

    fn from_offset(_: &TestOffset) -> TestZone {
        TestZone
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<TestOffset> {
        self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<TestOffset> {
        let winter = TestOffset { summer: false };
        let summer = TestOffset { summer: true };
        if *local < wall(3, 29, 2) {
            LocalResult::Single(winter)
        } else if *local < wall(3, 29, 3) {
            LocalResult::None
        } else if *local < wall(10, 25, 2) {
            LocalResult::Single(summer)
        } else if *local < wall(10, 25, 3) {
            LocalResult::Ambiguous(summer, winter)
        } else {
            LocalResult::Single(winter)
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> TestOffset {
        self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> TestOffset {
        let start = NaiveDate::from_ymd_opt(2026, 3, 29)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap();
        let end = NaiveDate::from_ymd_opt(2026, 10, 25)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap();
        TestOffset {
            summer: *utc >= start && *utc < end,
        }
    }
}
