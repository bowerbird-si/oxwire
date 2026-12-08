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
        serializer.serialize_str(&self.0.to_string())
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

fn atom(value: &ZonedDateTime) -> String {
    value.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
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
    let hours: i32 = digits.as_str().get(..2)?.parse().ok()?;
    let minutes: i32 = match digits.len() {
        2 => 0,
        4 => digits.as_str().get(2..)?.parse().ok()?,
        _ => return None,
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    jiff::tz::Offset::from_seconds(sign * (hours * 3600 + minutes * 60)).ok()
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
    EDIT_ZONE.with(|zone| parse(value, &zone.borrow()).map(|value| value.to_string()))
}

pub(crate) fn is_atom(value: &str) -> bool {
    absolute(value).is_some_and(|date| atom(&date) == value)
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
