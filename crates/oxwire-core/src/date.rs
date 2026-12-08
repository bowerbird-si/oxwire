use std::{cell::RefCell, marker::PhantomData};

use jiff::{Timestamp, ZonedDateTime, civil, tz::TimeZone};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::Value;

use crate::{
    PathError, Wire,
    value::{ScalarCodec, scalar_edit},
    wire::{Edit, Shape, leaf_get},
};

thread_local! {
    static EDIT_ZONE: RefCell<TimeZone> = const { RefCell::new(TimeZone::UTC) };
}

/// Apply the configured timezone during a synchronous wire edit. The timezone
/// is restored when the closure returns, including on unwind.
///
/// ~~~
/// use jiff::tz::TimeZone;
/// let zone = TimeZone::get("Europe/Brussels")?;
/// oxwire_core::with_date_timezone(zone, || {
///     // Wire edits of local date/times in this closure use Brussels time.
/// });
/// # Ok::<(), jiff::Error>(())
/// ~~~
pub fn with_date_timezone<T>(zone: TimeZone, edit: impl FnOnce() -> T) -> T {
    struct Restore(TimeZone);
    impl Drop for Restore {
        fn drop(&mut self) {
            EDIT_ZONE.with(|current| current.replace(self.0.clone()));
        }
    }
    let old = EDIT_ZONE.with(|current| current.replace(zone));
    let _restore = Restore(old);
    edit()
}

/// Static flavor of a Livewire DateTime value.
///
/// ```
/// use oxwire_core::{DateKind, NativeDate};
/// assert_eq!(NativeDate::PHP_KIND, "native");
/// ```
pub trait DateKind: 'static {
    /// Livewire's DateTime type tag.
    const PHP_KIND: &'static str;
}

macro_rules! kind {
    ($( $(#[$doc:meta])+ $name:ident = $tag:literal),+ $(,)?) => {$(
        $(#[$doc])+
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $name;
        impl DateKind for $name { const PHP_KIND: &'static str = $tag; }
    )+};
}

kind!(
    /// Native PHP DateTime.
    ///
    /// ```
    /// use oxwire_core::{DateKind, NativeDate};
    /// assert_eq!(NativeDate::PHP_KIND, "native");
    /// ```
    NativeDate = "native",
    /// Native PHP DateTimeImmutable.
    ///
    /// ```
    /// use oxwire_core::{DateKind, NativeImmutableDate};
    /// assert_eq!(NativeImmutableDate::PHP_KIND, "nativeImmutable");
    /// ```
    NativeImmutableDate = "nativeImmutable",
    /// Mutable Carbon DateTime.
    ///
    /// ```
    /// use oxwire_core::{DateKind, CarbonDate};
    /// assert_eq!(CarbonDate::PHP_KIND, "carbon");
    /// ```
    CarbonDate = "carbon",
    /// Immutable Carbon DateTime.
    ///
    /// ```
    /// use oxwire_core::{DateKind, CarbonImmutableDate};
    /// assert_eq!(CarbonImmutableDate::PHP_KIND, "carbonImmutable");
    /// ```
    CarbonImmutableDate = "carbonImmutable",
    /// Illuminate's Carbon DateTime.
    ///
    /// ```
    /// use oxwire_core::{DateKind, IlluminateDate};
    /// assert_eq!(IlluminateDate::PHP_KIND, "illuminate");
    /// ```
    IlluminateDate = "illuminate",
);

/// Zoned Rust date/time with a PHP-compatible ATOM snapshot projection.
///
/// ~~~
/// use oxwire_core::Date;
/// let date = Date::parse("2026-07-12T10:20:30+02:00", &jiff::tz::TimeZone::UTC)?;
/// assert_eq!(date.atom(), "2026-07-12T10:20:30+02:00");
/// # Ok::<(), oxwire_core::PathError>(())
/// ~~~
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Date<K: DateKind = IlluminateDate>(ZonedDateTime, PhantomData<K>);

impl Date<IlluminateDate> {
    /// Construct a date of the default Illuminate flavor.
    ///
    /// ```
    /// let elapsed = oxwire_core::Date::new("2026-03-08T10:00:00+00:00[UTC]".parse()?);
    /// assert_eq!(elapsed.atom(), "2026-03-08T10:00:00+00:00");
    /// # Ok::<(), jiff::Error>(())
    /// ```
    pub fn new(value: ZonedDateTime) -> Self {
        Self::with_kind(value)
    }

    /// Parse an offset, local datetime or date-only input with the default flavor.
    ///
    /// ```
    /// let date = oxwire_core::Date::parse("2026-03-08", &jiff::tz::TimeZone::UTC)?;
    /// assert!(date.atom().starts_with("2026-03-08"));
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn parse(input: &str, zone: &TimeZone) -> Result<Self, PathError> {
        Self::parse_with_kind(input, zone)
    }
}

impl<K: DateKind> Date<K> {
    /// Construct a date with this field's declared flavor.
    ///
    /// ```
    /// let date = oxwire_core::Date::<oxwire_core::CarbonDate>::with_kind(
    ///     "2026-03-08T10:00:00+00:00[UTC]".parse()?,
    /// );
    /// assert!(date.atom().starts_with("2026-03-08"));
    /// # Ok::<(), jiff::Error>(())
    /// ```
    pub fn with_kind(value: ZonedDateTime) -> Self {
        Self(value, PhantomData)
    }

    /// Parse an offset datetime, local datetime, or date-only input.
    ///
    /// ```
    /// let date = oxwire_core::Date::<oxwire_core::CarbonDate>::parse_with_kind(
    ///     "2026-03-08", &jiff::tz::TimeZone::UTC,
    /// )?;
    /// assert!(date.atom().starts_with("2026-03-08"));
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn parse_with_kind(input: &str, zone: &TimeZone) -> Result<Self, PathError> {
        parse(input, zone).map(Self::with_kind)
    }

    /// Borrow the Rust date/time value.
    ///
    /// ```
    /// let date = oxwire_core::Date::parse("2026-03-08", &jiff::tz::TimeZone::UTC)?;
    /// assert_eq!(date.zoned().year(), 2026);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn zoned(&self) -> &ZonedDateTime {
        &self.0
    }

    /// Render as PHP DateTime ATOM, including an explicit offset.
    ///
    /// ```
    /// let date = oxwire_core::Date::parse("2026-03-08", &jiff::tz::TimeZone::UTC)?;
    /// assert_eq!(date.atom(), "2026-03-08T00:00:00+00:00");
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn atom(&self) -> String {
        atom(&self.0)
    }
}

impl<K: DateKind> Serialize for Date<K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&zoned_string(&self.0))
    }
}

impl<'de, K: DateKind> Deserialize<'de> for Date<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let parsed = value
            .parse::<ZonedDateTime>()
            .ok()
            .or_else(|| absolute(&value))
            .ok_or_else(|| D::Error::custom("expected an offset or zoned datetime"))?;
        Ok(Self::with_kind(parsed))
    }
}

impl<K: DateKind> Wire for Date<K> {
    fn shape() -> Shape {
        Shape::Scalar(ScalarCodec::Date(K::PHP_KIND))
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        leaf_get(&self.atom(), path)
    }

    fn snapshot_value(&self) -> Result<Value, crate::Error> {
        Ok(Value::String(self.atom()))
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        scalar_edit(path, value)
    }
}

/// The zoned string that `Deserialize` reads back. A zoned string rounds an unnamed offset to whole minutes,
/// which would move the instant by the dropped seconds. Offsets like that only come from local mean time or an
/// explicit `+HH:MM:SS`, so those are written as a plain offset datetime instead.
fn zoned_string(value: &ZonedDateTime) -> String {
    if value.time_zone().iana_name().is_none() && value.offset().seconds() % 60 != 0 {
        return value.strftime("%Y-%m-%dT%H:%M:%S%.f%:z").to_string();
    }
    value.to_string()
}

/// PHP's `DATE_ATOM`. Its offset is whole minutes: seconds are dropped and the wall time is kept, so an offset of
/// `-00:00:30` prints as `-00:00`. Livewire sends this string to the browser, so the snapshot must match it.
fn atom(value: &ZonedDateTime) -> String {
    let seconds = value.offset().seconds();
    let minutes = seconds.unsigned_abs() / 60;
    format!(
        "{}{}{:02}:{:02}",
        value.datetime().strftime("%Y-%m-%dT%H:%M:%S"),
        if seconds < 0 { '-' } else { '+' },
        minutes / 60,
        minutes % 60,
    )
}

fn absolute(value: &str) -> Option<ZonedDateTime> {
    let (date, time) = value.split_once('T')?;
    if !date_shape(date)
        || !time
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b':' | b'.' | b'-' | b'+' | b'Z' | b'z'))
    {
        return None;
    }
    let dt: Timestamp = value.parse().ok()?;
    let zone = if time.ends_with(['Z', 'z']) {
        TimeZone::UTC
    } else {
        let offset_start = time.find(['+', '-'])?;
        TimeZone::fixed(parse_offset(&time[offset_start..])?)
    };
    Some(dt.to_zoned_datetime(zone))
}

fn parse_offset(text: &str) -> Option<jiff::tz::Offset> {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits = text.get(1..)?.replace(':', "");
    let field = |start: usize, end: usize| digits.as_str().get(start..end)?.parse::<i32>().ok();
    let hours = field(0, 2)?;
    // Zones before standardised time (local mean time) have offsets with seconds, which `atom` writes in full.
    let (minutes, seconds) = match digits.len() {
        2 => (0, 0),
        4 => (field(2, 4)?, 0),
        6 => (field(2, 4)?, field(4, 6)?),
        _ => return None,
    };
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    jiff::tz::Offset::from_seconds(sign * (hours * 3600 + minutes * 60 + seconds)).ok()
}

fn local(dt: civil::DateTime, zone: &TimeZone) -> Result<ZonedDateTime, jiff::Error> {
    use jiff::tz::{AmbiguousOffset, Offset};
    let zoned = zone.to_ambiguous_zoned_datetime(dt);
    match zoned.offset() {
        AmbiguousOffset::Fold { before, .. } => {
            // PHP tries the offset at the wall clock interpreted as UTC.
            // This selects the later occurrence in Brussels but the earlier
            // occurrence in New York. Always choose the post-gap wall time.
            if zone.to_offset(Offset::UTC.to_timestamp(dt)?) == before {
                zoned.earlier()
            } else {
                zoned.later()
            }
        }
        AmbiguousOffset::Gap { .. } => zoned.later(),
        AmbiguousOffset::Unambiguous { .. } => zoned.unambiguous(),
    }
}

fn date_shape(value: &str) -> bool {
    value.len() == 10 && value.as_bytes().get(4) == Some(&b'-') && value.as_bytes().get(7) == Some(&b'-')
}

fn parse(value: &str, zone: &TimeZone) -> Result<ZonedDateTime, PathError> {
    if let Some(value) = absolute(value) {
        return Ok(value);
    }
    if date_shape(value) {
        return value
            .parse::<civil::Date>()
            .and_then(|date| local(date.at(0, 0, 0, 0), zone))
            .map_err(|_| PathError::Date);
    }
    let Some((date, time)) = value.split_once('T') else {
        return Err(PathError::Date);
    };
    if !date_shape(date)
        || !matches!(time.len(), 5 | 8)
        || !time.bytes().all(|c| c.is_ascii_digit() || c == b':')
    {
        return Err(PathError::Date);
    }
    value
        .parse::<civil::DateTime>()
        .and_then(|dt| local(dt, zone))
        .map_err(|_| PathError::Date)
}

pub(crate) fn edit_date(value: &str) -> Result<String, PathError> {
    EDIT_ZONE.with(|zone| parse(value, &zone.borrow()).map(|value| zoned_string(&value)))
}

pub(crate) fn is_atom(value: &str) -> bool {
    // PHP writes a negative offset under a minute as `-00:00`, which reads back as UTC.
    let canonical = value.strip_suffix("-00:00").map(|head| format!("{head}+00:00"));
    absolute(value).is_some_and(|date| atom(&date) == canonical.as_deref().unwrap_or(value))
}

/// A civil time field for time-only inputs. Unlike Date, this has no day or
/// offset and is projected as a plain string.
///
/// ~~~
/// use oxwire_core::WireTime;
/// let time: WireTime = "23:05".parse()?;
/// assert_eq!(time.civil().hour(), 23);
/// # Ok::<(), oxwire_core::PathError>(())
/// ~~~
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WireTime(civil::Time);

impl WireTime {
    /// Borrow the civil time value.
    ///
    /// ```
    /// let time: oxwire_core::WireTime = "13:45:00".parse()?;
    /// assert_eq!(time.civil().hour(), 13);
    /// # Ok::<(), oxwire_core::PathError>(())
    /// ```
    pub fn civil(&self) -> civil::Time {
        self.0
    }
}

impl std::str::FromStr for WireTime {
    type Err = PathError;

    fn from_str(text: &str) -> Result<Self, PathError> {
        if !matches!(text.len(), 5 | 8) || !text.bytes().all(|ch| ch.is_ascii_digit() || ch == b':') {
            return Err(PathError::Date);
        }
        text.parse().map(Self).map_err(|_| PathError::Date)
    }
}

impl Serialize for WireTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.strftime("%H:%M:%S").to_string())
    }
}

impl<'de> Deserialize<'de> for WireTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

impl Wire for WireTime {
    fn shape() -> Shape {
        Shape::Scalar(ScalarCodec::Time)
    }

    fn read(&self, path: &[&str]) -> Result<Value, PathError> {
        leaf_get(self, path)
    }

    fn edit(&self, path: &[&str], value: Option<Value>) -> Result<Edit<Self>, PathError> {
        scalar_edit(path, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Found by the `date_input` fuzz target. Livewire 4.4.11 accepts offsets with seconds but sends only minutes
    // (PHP's `DATE_ATOM` drops the seconds and keeps the wall time), so the snapshot string has to match that,
    // while serde and wire edits keep the exact offset.
    #[test]
    fn offsets_with_seconds_follow_php_on_the_wire_and_stay_exact_inside() {
        let zone = TimeZone::get("Australia/Lord_Howe").unwrap();
        let date = Date::parse("1011-02-05T01:45", &zone).unwrap();
        assert_eq!(date.atom(), "1011-02-05T01:45:00+10:36");
        let fixed = Date::parse("2026-07-12T10:20:30.5+02:03:59", &TimeZone::UTC).unwrap();
        assert_eq!(fixed.atom(), "2026-07-12T10:20:30+02:03");
        let negative = Date::parse("2026-07-12T10:20:30-00:00:30", &TimeZone::UTC).unwrap();
        assert_eq!(negative.atom(), "2026-07-12T10:20:30-00:00");
        assert!(is_atom("2026-07-12T10:20:30-00:00"));
        assert!(is_atom("2026-07-12T10:20:30+02:03"));
        assert!(!is_atom("2026-07-12T10:20:30+02:03:59"));
        // The wire spelling hydrates as PHP does: to the minute, so the instant moves.
        let wire = Date::parse(&fixed.atom(), &TimeZone::UTC).unwrap();
        assert_eq!(wire.atom(), fixed.atom());
        assert_eq!(wire.zoned().offset().seconds(), 2 * 3600 + 3 * 60);
        // Serde and wire edits keep the exact offset.
        let json = serde_json::to_value(&fixed).unwrap();
        assert_eq!(json, "2026-07-12T10:20:30.5+02:03:59");
        let back: Date = serde_json::from_value(json).unwrap();
        assert_eq!(back.zoned().timestamp(), fixed.zoned().timestamp());
        assert_eq!(
            edit_date("2026-07-12T10:20:30+02:03:59").unwrap(),
            "2026-07-12T10:20:30+02:03:59"
        );
        assert!(Date::parse("1011-02-05T01:45:00+10:36:60", &TimeZone::UTC).is_err());
        assert!(Date::parse("1011-02-05T01:45:00+10:36:2", &TimeZone::UTC).is_err());
    }
}
