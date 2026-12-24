//! Health check-ins: when a member asked to be asked how they are, and what they answered.
//! Answers are the member's own; nothing here words them, so nothing here can log or repeat them.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, NaiveTime, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::shared::domain::todo::{next_repeat, parse_clock, Every, Tz};

pub const LOWEST: u8 = 1;
pub const HIGHEST: u8 = 5;
pub const MAX_NOTE_CHARS: usize = 500;
/// A check-in the Pond could not ask for this long is skipped: an evening's question is no use
/// the next morning.
pub const LATE_AFTER_MINUTES: i64 = 120;
/// The time a plan starts from until the member picks their own.
const DEFAULT_HOUR: u32 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckInQuestion {
    Sleep,
    Energy,
    Mood,
    Pain,
}

impl CheckInQuestion {
    pub const ALL: [Self; 4] = [Self::Sleep, Self::Energy, Self::Mood, Self::Pain];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sleep => "sleep",
            Self::Energy => "energy",
            Self::Mood => "mood",
            Self::Pain => "pain",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|q| q.as_str() == raw)
    }
}

/// Why a plan or an answer was refused. None of them quotes what was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CheckInError {
    #[error("a check-in repeats every day, every weekday or on chosen days of the week")]
    NoSuchCadence,
    #[error("the time must be a time of day such as 20:00")]
    NoSuchTime,
    #[error("choose at least one day of the week, 1 (Monday) to 7 (Sunday)")]
    NoDays,
    #[error("choose at least one question")]
    NoQuestions,
    #[error("the questions are sleep, energy, mood and pain")]
    NoSuchQuestion,
    #[error("an answer is a number from 1 to 5")]
    OutOfRange,
    #[error("answer at least one question or write a note")]
    Empty,
    #[error("a note is at most 500 characters")]
    NoteTooLong,
}

/// When a member is asked, and what. Off until they turn it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckInPlan {
    pub profile_id: String,
    pub on: bool,
    /// Never [`Every::Month`].
    pub every: Every,
    /// In the household's own time.
    pub at: NaiveTime,
    /// ISO weekdays, 1 is Monday; empty unless `every` is a week.
    pub days: Vec<u32>,
    pub questions: Vec<CheckInQuestion>,
    /// When the member is asked next; `None` while the plan is off.
    pub next_at: Option<DateTime<Utc>>,
    /// The timezone `next_at` was worked out in; empty until it was.
    pub zone: String,
}

impl CheckInPlan {
    /// What a member who chose nothing has: off, and every evening with every question once on.
    pub fn off(profile_id: &str) -> Self {
        Self {
            profile_id: profile_id.to_string(),
            on: false,
            every: Every::Day,
            at: NaiveTime::from_hms_opt(DEFAULT_HOUR, 0, 0).unwrap_or_default(),
            days: Vec::new(),
            questions: CheckInQuestion::ALL.to_vec(),
            next_at: None,
            zone: String::new(),
        }
    }

    /// The member's choices, checked; [`Self::scheduled`] gives it its next time.
    pub fn new(
        profile_id: &str,
        on: bool,
        every: &str,
        at: &str,
        days: &[u32],
        questions: &[String],
    ) -> Result<Self, CheckInError> {
        let every = Every::parse(every)
            .filter(|every| *every != Every::Month)
            .ok_or(CheckInError::NoSuchCadence)?;
        // To the minute, as it is shown: seconds before midnight, the clock would only look after it.
        let at = parse_clock(at)
            .and_then(|at| at.with_second(0))
            .ok_or(CheckInError::NoSuchTime)?;
        let mut days = match every {
            Every::Week => days.to_vec(),
            _ => Vec::new(),
        };
        days.sort_unstable();
        days.dedup();
        if every == Every::Week && (days.is_empty() || days.iter().any(|d| !(1..=7).contains(d))) {
            return Err(CheckInError::NoDays);
        }
        let mut questions = questions
            .iter()
            .map(|raw| CheckInQuestion::parse(raw).ok_or(CheckInError::NoSuchQuestion))
            .collect::<Result<Vec<_>, _>>()?;
        questions.sort_unstable();
        questions.dedup();
        if questions.is_empty() {
            return Err(CheckInError::NoQuestions);
        }
        Ok(Self {
            profile_id: profile_id.to_string(),
            on,
            every,
            at,
            days,
            questions,
            next_at: None,
            zone: String::new(),
        })
    }

    /// The plan with its next time after `now` set, or cleared while it is off.
    pub fn scheduled(mut self, now: DateTime<Utc>, tz: Tz) -> Self {
        self.next_at = if self.on {
            self.next_after(now, tz)
        } else {
            None
        };
        self.zone = tz.name().to_string();
        self
    }

    /// Whether both ask at the same times, whatever they ask.
    pub fn asks_when(&self, other: &Self) -> bool {
        (self.on, self.every, self.at) == (other.on, other.every, other.at)
            && self.days == other.days
            && self.zone == other.zone
    }

    /// The first time the plan falls strictly after `after`, in `tz`.
    pub fn next_after(&self, after: DateTime<Utc>, tz: Tz) -> Option<DateTime<Utc>> {
        next_repeat(self.every, self.at, &self.days, after, tz)
    }
}

/// What a member answered on one day. A question left out was skipped.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct CheckIn {
    pub id: String,
    #[serde(skip)]
    pub profile_id: String,
    /// The day, in the household's own time.
    pub asked_on: NaiveDate,
    pub answers: BTreeMap<CheckInQuestion, u8>,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Names the entry and never what it says, so a stray `{:?}` puts nobody's health in a log.
impl std::fmt::Debug for CheckIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckIn")
            .field("id", &self.id)
            .field("asked_on", &self.asked_on)
            .finish_non_exhaustive()
    }
}

impl CheckIn {
    pub fn new(
        profile_id: &str,
        asked_on: NaiveDate,
        answers: BTreeMap<CheckInQuestion, u8>,
        note: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Self, CheckInError> {
        if answers.values().any(|a| !(LOWEST..=HIGHEST).contains(a)) {
            return Err(CheckInError::OutOfRange);
        }
        let note = note.map(str::trim).filter(|n| !n.is_empty());
        if note.is_some_and(|n| n.chars().count() > MAX_NOTE_CHARS) {
            return Err(CheckInError::NoteTooLong);
        }
        if answers.is_empty() && note.is_none() {
            return Err(CheckInError::Empty);
        }
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            profile_id: profile_id.to_string(),
            asked_on,
            answers,
            note: note.map(str::to_string),
            created_at: now,
            updated_at: now,
        })
    }
}

/// How one question was answered over some days.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Trend {
    pub question: CheckInQuestion,
    pub average: f32,
    pub lowest: u8,
    pub highest: u8,
    /// Each day it was answered, oldest first.
    pub days: Vec<(NaiveDate, u8)>,
}

/// One trend for each question answered at least once. A note is never read.
pub fn trends(entries: &[CheckIn]) -> Vec<Trend> {
    CheckInQuestion::ALL
        .into_iter()
        .filter_map(|question| {
            let mut days: Vec<(NaiveDate, u8)> = entries
                .iter()
                .filter_map(|e| Some((e.asked_on, *e.answers.get(&question)?)))
                .collect();
            days.sort_unstable();
            let given = || days.iter().map(|(_, answer)| *answer);
            let (lowest, highest) = (given().min()?, given().max()?);
            let average = given().map(f32::from).sum::<f32>() / days.len() as f32;
            Some(Trend {
                question,
                average,
                lowest,
                highest,
                days,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Weekday};

    const NAIROBI: Tz = chrono_tz::Africa::Nairobi;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse().unwrap()
    }

    fn day(raw: &str) -> NaiveDate {
        raw.parse().unwrap()
    }

    fn plan(every: &str, at: &str, days: &[u32]) -> Result<CheckInPlan, CheckInError> {
        CheckInPlan::new("ada", true, every, at, days, &["sleep".into()])
    }

    fn entry(on: &str, answers: &[(CheckInQuestion, u8)], note: Option<&str>) -> CheckIn {
        let answers = answers.iter().copied().collect();
        CheckIn::new("ada", day(on), answers, note, at("2026-12-23T18:00:00Z")).unwrap()
    }

    #[test]
    fn nobody_is_asked_until_they_turn_it_on() {
        let off = CheckInPlan::off("ada");
        assert!(!off.on);
        assert_eq!(
            off.scheduled(at("2026-12-23T00:00:00Z"), NAIROBI).next_at,
            None
        );
    }

    #[test]
    fn a_plan_is_checked_and_its_choices_put_in_order() {
        let kept = CheckInPlan::new(
            "ada",
            true,
            "week",
            "7:30 pm",
            &[4, 1, 4],
            &["pain".into(), " Sleep ".into(), "pain".into()],
        )
        .unwrap();
        assert_eq!(kept.days, [1, 4]);
        assert_eq!(
            kept.questions,
            [CheckInQuestion::Sleep, CheckInQuestion::Pain]
        );
        assert_eq!(kept.at, NaiveTime::from_hms_opt(19, 30, 0).unwrap());
        assert!(
            plan("day", "20:00", &[3]).unwrap().days.is_empty(),
            "days are a week's"
        );

        assert_eq!(
            plan("month", "20:00", &[1]),
            Err(CheckInError::NoSuchCadence)
        );
        assert_eq!(plan("day", "teatime", &[]), Err(CheckInError::NoSuchTime));
        assert_eq!(plan("day", "23:59:45", &[]), plan("day", "23:59", &[]));
        assert_eq!(plan("week", "20:00", &[]), Err(CheckInError::NoDays));
        assert_eq!(plan("week", "20:00", &[1, 8]), Err(CheckInError::NoDays));
        let asking = |questions: &[String]| {
            CheckInPlan::new("ada", true, "day", "20:00", &[], questions).unwrap_err()
        };
        assert_eq!(asking(&[]), CheckInError::NoQuestions);
        assert_eq!(asking(&["weight".into()]), CheckInError::NoSuchQuestion);
    }

    #[test]
    fn the_next_time_is_after_now_in_the_households_time() {
        // 20:00 in Nairobi is 17:00 UTC. The 23rd is a Wednesday.
        let evening = at("2026-12-23T17:00:00Z");
        let daily = plan("day", "20:00", &[]).unwrap();
        let before = evening - chrono::Duration::minutes(1);
        assert_eq!(daily.next_after(before, NAIROBI), Some(evening));
        let tomorrow = at("2026-12-24T17:00:00Z");
        assert_eq!(daily.next_after(evening, NAIROBI), Some(tomorrow));

        let friday = at("2026-12-25T17:00:00Z");
        let weekdays = plan("weekday", "20:00", &[]).unwrap();
        assert_eq!(
            weekdays.next_after(friday, NAIROBI),
            Some(at("2026-12-28T17:00:00Z"))
        );
        let sundays = plan("week", "20:00", &[7]).unwrap();
        let next = sundays.next_after(evening, NAIROBI).unwrap();
        assert_eq!(next.weekday(), Weekday::Sun);
    }

    #[test]
    fn a_plan_keeps_its_local_time_when_the_clocks_change() {
        let london = chrono_tz::Europe::London;
        let daily = plan("day", "20:00", &[]).unwrap();
        // The clocks go forward on 29 March 2026 and back on 25 October.
        for (after, next) in [
            ("2026-03-28T20:00:00Z", "2026-03-29T19:00:00Z"),
            ("2026-10-24T19:00:00Z", "2026-10-25T20:00:00Z"),
        ] {
            assert_eq!(daily.next_after(at(after), london), Some(at(next)));
        }
    }

    #[test]
    fn an_entry_needs_something_in_it_and_only_answers_on_the_scale() {
        let new = |answers: &[(CheckInQuestion, u8)], note: Option<&str>| {
            let answers = answers.iter().copied().collect();
            CheckIn::new(
                "ada",
                day("2026-12-23"),
                answers,
                note,
                at("2026-12-23T18:00:00Z"),
            )
        };
        assert_eq!(new(&[], Some("  ")), Err(CheckInError::Empty));
        for answer in [0, 6] {
            assert_eq!(
                new(&[(CheckInQuestion::Mood, answer)], None),
                Err(CheckInError::OutOfRange)
            );
        }
        let long = "x".repeat(MAX_NOTE_CHARS + 1);
        assert_eq!(new(&[], Some(&long)), Err(CheckInError::NoteTooLong));
        assert_eq!(
            new(&[], Some(" slept in ")).unwrap().note.as_deref(),
            Some("slept in")
        );
    }

    #[test]
    fn an_entry_printed_for_a_log_says_nothing_of_its_answers() {
        let printed = format!(
            "{:?}",
            entry(
                "2026-12-23",
                &[(CheckInQuestion::Pain, 5)],
                Some("my back again")
            )
        );
        assert!(
            !printed.contains("back") && !printed.to_lowercase().contains("pain"),
            "{printed}"
        );
    }

    #[test]
    fn trends_cover_the_days_answered_and_leave_the_notes_out() {
        let entries = [
            entry(
                "2026-12-23",
                &[(CheckInQuestion::Sleep, 5)],
                Some("the baby slept"),
            ),
            entry("2026-12-22", &[], Some("too tired")),
            entry(
                "2026-12-21",
                &[(CheckInQuestion::Sleep, 2), (CheckInQuestion::Pain, 1)],
                None,
            ),
        ];
        let found = trends(&entries);
        assert_eq!(found.len(), 2, "one for each question answered");
        assert_eq!(found[0].question, CheckInQuestion::Sleep);
        assert_eq!(
            (found[0].average, found[0].lowest, found[0].highest),
            (3.5, 2, 5)
        );
        assert_eq!(
            found[0].days,
            [(day("2026-12-21"), 2), (day("2026-12-23"), 5)]
        );
        let told = serde_json::to_string(&found).unwrap();
        assert!(!told.contains("baby") && !told.contains("tired"), "{told}");
        assert!(trends(&[]).is_empty());
    }
}
