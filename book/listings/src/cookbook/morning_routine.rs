//! "A morning routine from a calendar".

// ANCHOR: morning_routine
use crabode::answer::{CalendarEvent, DayOrTime};
use crabode::jiff::civil::time;
use crabode::jiff::{SignedDuration, Timestamp};
use crabode::prelude::*;

use crate::generated::entities::{calendar, light, switch};
use crate::generated::prelude::*;

const LEAD: SignedDuration = SignedDuration::from_mins(90);

fn wake_up_at(now: Timestamp, usual: Timestamp, events: &[CalendarEvent]) -> Option<Timestamp> {
    if events
        .iter()
        .any(|event| event.is_all_day() && event.summary() == "Day off")
    {
        return None;
    }
    let first = events
        .iter()
        .filter_map(|event| match event.start() {
            DayOrTime::Time(start) if start > now => Some(start),
            DayOrTime::Time(_) | DayOrTime::Day(_) => None,
        })
        .min();
    match first.and_then(|start| start.checked_sub(LEAD).ok()) {
        Some(early) if early < usual => Some(early),
        _ => Some(usual),
    }
}

async fn morning_routine(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_time(time(5, 0, 0, 0)).await;

        let today = ha.now().start_of_day()?;
        let tomorrow = today.tomorrow()?.start_of_day()?;
        let events = ha
            .calendar_events(calendar::FAMILY, today.timestamp(), tomorrow.timestamp())
            .await?;

        let usual = today.with().time(time(7, 0, 0, 0)).build()?.timestamp();
        let Some(wake_up) = wake_up_at(ha.now_timestamp(), usual, &events) else {
            continue;
        };
        ha.sleep_until(wake_up).await;
        ha.call(&light::KITCHEN.turn_on().brightness_pct(40))
            .await?;
        ha.call(&switch::COFFEE_MACHINE.turn_on()).await?;
    }
}
// ANCHOR_END: morning_routine

#[cfg(test)]
mod tests {
    use crabode::jiff::civil::date;
    use crabode::testkit::{Scenario, call, off};

    use super::*;

    const ZONE: &str = "Europe/Berlin";

    fn scenario(events: Vec<CalendarEvent>) -> Scenario {
        Scenario::new()
            .starting_at(date(2026, 12, 22).at(4, 50, 0, 0), ZONE)
            .state(light::KITCHEN, off())
            .state(switch::COFFEE_MACHINE, off())
            .calendar(calendar::FAMILY, events)
            .automation("morning_routine", morning_routine)
    }

    fn asked_for_the_day() -> ServiceCall {
        ServiceCall::new("calendar", "get_events")
            .target(calendar::FAMILY)
            .field("start_date_time", "2026-12-21T23:00:00+00:00")
            .field("end_date_time", "2026-12-22T23:00:00+00:00")
    }

    fn routine() -> [ServiceCall; 2] {
        [
            call(&light::KITCHEN.turn_on().brightness_pct(40)),
            call(&switch::COFFEE_MACHINE.turn_on()),
        ]
    }

    // ANCHOR: morning_routine_test
    #[tokio::test(start_paused = true)]
    async fn the_routine_starts_at_seven_on_an_ordinary_day() -> Result<(), crabode::jiff::Error> {
        let run = scenario(vec![]).start().await;

        run.advance(Duration::from_secs(10 * 60)).await;
        run.expect_call(&asked_for_the_day());
        run.advance(Duration::from_secs(2 * 3600 - 1)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_calls(routine());

        run.finish().await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_early_event_moves_the_routine_ninety_minutes_before_it()
    -> Result<(), crabode::jiff::Error> {
        let flight = date(2026, 12, 22).at(7, 30, 0, 0).in_tz(ZONE)?;
        let landing = date(2026, 12, 22).at(9, 0, 0, 0).in_tz(ZONE)?;
        let events = vec![CalendarEvent::new(
            "Flight",
            flight.timestamp(),
            landing.timestamp(),
        )];
        let run = scenario(events).start().await;

        run.advance(Duration::from_secs(10 * 60)).await;
        run.expect_call(&asked_for_the_day());
        // 06:00 is ninety minutes before 07:30.
        run.advance(Duration::from_secs(60 * 60)).await;
        let at = run.expect_calls(routine());
        assert_eq!(at, Duration::from_secs(70 * 60));

        run.finish().await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_event_that_has_begun_already_does_not_count() -> Result<(), crabode::jiff::Error> {
        let began = date(2026, 12, 21).at(22, 0, 0, 0).in_tz(ZONE)?;
        let ends = date(2026, 12, 22).at(2, 0, 0, 0).in_tz(ZONE)?;
        let events = vec![CalendarEvent::new(
            "Night shift",
            began.timestamp(),
            ends.timestamp(),
        )];
        let run = scenario(events).start().await;

        run.advance(Duration::from_secs(10 * 60)).await;
        run.expect_call(&asked_for_the_day());
        run.advance(Duration::from_secs(2 * 3600)).await;
        run.expect_calls(routine());

        run.finish().await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_day_off_has_no_routine() {
        let day_off = CalendarEvent::new("Day off", date(2026, 12, 22), date(2026, 12, 23));
        let run = scenario(vec![day_off]).start().await;

        run.advance(Duration::from_secs(10 * 60)).await;
        run.expect_call(&asked_for_the_day());
        run.expect_nothing_for(Duration::from_secs(20 * 3600)).await;

        run.finish().await;
    }
    // ANCHOR_END: morning_routine_test
}
