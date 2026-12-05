use time::{
    Date, OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description,
};

pub(crate) const DAY_MS: i64 = 86_400_000;

pub(crate) fn millis(s: &str) -> Option<i64> {
    let date = OffsetDateTime::parse(s, &Rfc3339).ok().or_else(|| {
        Date::parse(s, format_description!("[year]-[month]-[day]"))
            .ok()
            .map(|d| d.midnight().assume_utc())
    })?;
    i64::try_from(date.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

pub(crate) fn iso(ms: i64) -> Option<String> {
    let date = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()?;
    date.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
    ))
    .ok()
}

pub(crate) fn hour(ms: i64) -> u8 {
    let utc = || ms.div_euclid(3_600_000).rem_euclid(24) as u8;
    #[cfg(test)]
    if UTC.get() {
        return utc();
    }
    static ZONE: std::sync::LazyLock<jiff::tz::TimeZone> =
        std::sync::LazyLock::new(jiff::tz::TimeZone::system);
    jiff::Timestamp::from_millisecond(ms).map_or_else(
        |_| utc(),
        |timestamp| ZONE.to_datetime(timestamp).hour() as u8,
    )
}

#[cfg(test)]
thread_local! { static UTC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
pub(crate) struct TestUtc(bool);
#[cfg(test)]
impl TestUtc {
    pub(crate) fn set() -> Self {
        Self(UTC.replace(true))
    }
}
#[cfg(test)]
impl Drop for TestUtc {
    fn drop(&mut self) {
        UTC.set(self.0);
    }
}
