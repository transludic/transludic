//! The `expires=` date of a cookie.
//!
//! The text is read the way `InternetTimeToSystemTime` reads it, as recorded by runs of Wine 12.0-rc1 (the
//! probes tools/wineprobe/wininet_dates.c and wininet_dates3.c; the tests in tests_cookie_dates.rs replay
//! their output) and by the table of accepted forms in Wine's dlls/wininet/tests/internet.c
//! (test_InternetTimeToSystemTime). The grammar these runs show:
//!
//!  - leading blanks are skipped; the first word is the weekday, either a number 0..=6 or the first three
//!    letters of a day name (any case) followed by something that is not a letter or digit;
//!  - then the date, in one of two orders:
//!    day month year (`07 Jan 2039`, `07-01-2039`, `07*01/2039`; the month is a number or a name whose first
//!    three letters count) or month day year (`Jan 7 2039`, asctime's `Jan 7 12:06:35 2039`);
//!  - a time is three numbers (hour, minute, second) with any characters between them and may be left
//!    out in part; it comes before the year when the first number after the day is followed by a colon;
//!  - a year of 0..=79 is 20xx and one of 80..=99 is 19xx, any other number is taken as written;
//!  - what follows (`GMT`, `UTC`, a zone, a fraction of a second, anything else) is ignored.
//!
//! Dates the grammar does not read, and fields out of range (month 13, hour 24, second 60, 30 February,
//! 31 April; February has 29 days in every year, as in the runs), count as not a date.
//!
//! A date without a weekday, or with the full day name (`Friday, 07-Jan-39 ...`, `07 Jan 2039 ...`), is not read
//! by the runs and so not here, although the review (finding 20) expects such dates to be accepted: the cookie is then
//! treated as expired, as the runs treat it. If a game needs those forms the reader has to be widened on
//! purpose, with a test row that says why.
//!
//! Deliberately different from the runs: a time that is not there is midnight (the runs fill it from the
//! clock, which only matters on the day of expiry), and a `;` ends the value because attributes are split
//! at it first (the runs read `Fri; 07 Jan 2039 12:06:35 GMT` as a date).

const DAYS: [&[u8; 3]; 7] = [b"sun", b"mon", b"tue", b"wed", b"thu", b"fri", b"sat"];
const MONTHS: [&[u8; 3]; 12] = [
    b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec",
];

/// A date as read, before its fields are checked.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) struct Date {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}

struct Reader<'a> {
    s: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn skip(&mut self, pred: impl Fn(u8) -> bool) {
        while self.peek().is_some_and(&pred) {
            self.at = self.at.saturating_add(1);
        }
    }

    /// The run of digits at the current position.
    fn digits(&mut self) -> Option<i64> {
        let start = self.at;
        self.skip(|b| b.is_ascii_digit());
        let run = self.s.get(start..self.at)?;
        if run.is_empty() {
            return None;
        }
        let mut n: i64 = 0;
        for &d in run {
            n = n
                .saturating_mul(10)
                .saturating_add(i64::from(d.saturating_sub(b'0')));
        }
        Some(n)
    }

    /// The next number, however many other characters come before it.
    fn number(&mut self) -> Option<i64> {
        self.skip(|b| !b.is_ascii_digit());
        self.digits()
    }

    /// The name at the current position, as an index into `names`; its first three letters count. With
    /// `whole_word` the rest of the word is read too, otherwise only the three letters are.
    fn name(&mut self, names: &[&[u8; 3]], whole_word: bool) -> Option<usize> {
        let start = self.at;
        let head = self.s.get(start..start.saturating_add(3))?;
        let found = names.iter().position(|n| head.eq_ignore_ascii_case(*n))?;
        self.at = start.saturating_add(3);
        if whole_word {
            self.skip(|b| b.is_ascii_alphabetic());
        }
        Some(found)
    }
}

fn weekday(r: &mut Reader) -> Option<()> {
    match r.peek()? {
        b'0'..=b'9' => (r.digits()? <= 6).then_some(()),
        b if b.is_ascii_alphabetic() => {
            let head = r.s.get(r.at..r.at.saturating_add(3))?;
            DAYS.iter()
                .find(|d| head.eq_ignore_ascii_case(d.as_slice()))?;
            r.at = r.at.saturating_add(3);
            // `Friday` and `Fridayx` are not a weekday.
            (!r.peek().is_some_and(|b| b.is_ascii_alphanumeric())).then_some(())
        }
        _ => None,
    }
}

fn full_year(year: i64) -> i64 {
    match year {
        0..=79 => year.saturating_add(2000),
        80..=99 => year.saturating_add(1900),
        _ => year,
    }
}

/// Reads hour, minute and second; the ones that are not there stay 0.
fn time(r: &mut Reader) -> [i64; 3] {
    let mut hms = [0i64; 3];
    for slot in &mut hms {
        match r.number() {
            Some(n) => *slot = n,
            None => break,
        }
    }
    hms
}

/// Whether the number that comes next is followed by a colon, i.e. starts a time.
fn time_follows(r: &Reader) -> bool {
    let mut p = Reader { s: r.s, at: r.at };
    p.number().is_some() && p.peek() == Some(b':')
}

/// Reads the text of an `expires=` attribute; None when it is not a date this grammar reads. The fields
/// are not checked yet (`Date::seconds` does that).
pub(super) fn parse(text: &str) -> Option<Date> {
    let mut r = Reader {
        s: text.as_bytes(),
        at: 0,
    };
    r.skip(|b| b == b' ' || b == b'\t');
    weekday(&mut r)?;
    r.skip(|b| !b.is_ascii_alphanumeric());
    let (month, day) = if r.peek()?.is_ascii_alphabetic() {
        // Month first. Only the three letters are the month; the day must follow after separators.
        let month = r.name(&MONTHS, false)?;
        r.skip(|b| !b.is_ascii_alphanumeric());
        (i64::try_from(month).ok()?.saturating_add(1), r.digits()?)
    } else {
        let day = r.digits()?;
        r.skip(|b| !b.is_ascii_alphanumeric());
        let month = if r.peek()?.is_ascii_alphabetic() {
            i64::try_from(r.name(&MONTHS, true)?)
                .ok()?
                .saturating_add(1)
        } else {
            r.digits()?
        };
        (month, day)
    };
    let (year, [hour, minute, second]) = if time_follows(&r) {
        let hms = time(&mut r);
        (r.number()?, hms)
    } else {
        let year = r.number()?;
        (year, time(&mut r))
    };
    Some(Date {
        year: full_year(year),
        month,
        day,
        hour,
        minute,
        second,
    })
}

/// Days since 1970-01-01 of a proleptic Gregorian date (month 1..=12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 {
        year.saturating_sub(1)
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = month.saturating_add(9).rem_euclid(12);
    let doy = mp
        .saturating_mul(153)
        .saturating_add(2)
        .div_euclid(5)
        .saturating_add(day)
        .saturating_sub(1);
    let doe = yoe
        .saturating_mul(365)
        .saturating_add(yoe.div_euclid(4))
        .saturating_sub(yoe.div_euclid(100))
        .saturating_add(doy);
    era.saturating_mul(146_097)
        .saturating_add(doe)
        .saturating_sub(719_468)
}

impl Date {
    /// Seconds since 1970-01-01 UTC, or None when a field is out of range.
    pub(super) fn seconds(&self) -> Option<i64> {
        let days_in_month = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => 29,
            _ => return None,
        };
        if !(1..=days_in_month).contains(&self.day)
            || !(0..=23).contains(&self.hour)
            || !(0..=59).contains(&self.minute)
            || !(0..=59).contains(&self.second)
        {
            return None;
        }
        days_from_civil(self.year, self.month, self.day)
            .checked_mul(86_400)?
            .checked_add(
                self.hour
                    .saturating_mul(3600)
                    .saturating_add(self.minute.saturating_mul(60))
                    .saturating_add(self.second),
            )
    }
}
