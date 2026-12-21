//! The listings of "Service calls" (3.4).
#![allow(dead_code, clippy::unused_async)]

// ANCHOR: typed
use crabode::prelude::*;

use crate::generated::entities::{calendar, input_select, light, todo, weather};
use crate::generated::prelude::*;

async fn evening(ha: Ha) -> AutomationResult {
    ha.call(&light::PORCH.turn_on().brightness_pct(40).transition(2.0))
        .await?;
    ha.call(&[light::KITCHEN, light::LIVING_ROOM_CEILING].turn_off())
        .await?;
    Ok(())
}
// ANCHOR_END: typed

// ANCHOR: outcome
use crabode::call::ServiceErrorKind;

async fn good_night(ha: Ha) -> AutomationResult {
    ha.wait_until_next(input_select::HOUSE_MODE.option_is("Night"))
        .await;
    let lights = [light::BEDROOM, light::KITCHEN, light::PORCH];
    match ha.call(&lights.turn_off()).await {
        Ok(outcome) if outcome.was_sent() => tracing::info!("the lights are off"),
        Ok(outcome) => tracing::info!(?outcome, "nothing was sent"),
        Err(error) if error.outcome_unknown() => {
            tracing::warn!(%error, "the lights may or may not be off");
        }
        Err(error) if matches!(error.kind(), ServiceErrorKind::Refused(_)) => {
            tracing::warn!(%error, "Home Assistant said no");
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
// ANCHOR_END: outcome

// ANCHOR: unsupported
async fn fade_in(ha: Ha) -> AutomationResult {
    match ha.call(&light::PORCH.turn_on().transition(2.0)).await {
        Ok(_) => {}
        Err(error) if matches!(error.kind(), ServiceErrorKind::Unsupported(_)) => {
            tracing::warn!(%error, "the porch light cannot fade");
            ha.call(&light::PORCH.turn_on()).await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
// ANCHOR_END: unsupported

// ANCHOR: rate_limit
async fn blink_forever(ha: Ha) -> AutomationResult {
    loop {
        ha.call(&light::PORCH.toggle()).await?;
    }
}
// ANCHOR_END: rate_limit

// ANCHOR: by_hand
async fn dim_by_hand(ha: Ha) -> AutomationResult {
    let call = ServiceCall::new("light", "turn_on")
        .target(light::PORCH)
        .field("brightness_pct", 40);
    ha.call(&call).await?;
    Ok(())
}
// ANCHOR_END: by_hand

// ANCHOR: ask_and_do
use crabode::answer::TodoItem;

async fn ask_and_do(ha: Ha) -> AutomationResult {
    let outcome = ha.call(&light::PORCH.turn_on()).await?;
    tracing::info!(sent = outcome.was_sent(), "turned on");

    let groceries = todo::GROCERIES.get_items();
    match ha.call_for_response(&groceries).await {
        Err(error) if matches!(error.kind(), ServiceErrorKind::DryRun) => {
            tracing::info!("call_for_response is not sent in dry-run mode");
        }
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let answer = ha.query(&groceries).await?;
    let items = TodoItem::list_from(&answer, todo::GROCERIES)?;
    tracing::info!(items = items.len(), "on the list");
    Ok(())
}
// ANCHOR_END: ask_and_do

// ANCHOR: typed_answers
use crabode::answer::ForecastKind;
use crabode::jiff::SignedDuration;

async fn morning_briefing(ha: Ha) -> AutomationResult {
    let now = ha.now_timestamp();
    let tomorrow = now.checked_add(SignedDuration::from_hours(24))?;
    for event in ha.calendar_events(calendar::FAMILY, now, tomorrow).await? {
        tracing::info!(
            summary = event.summary(),
            all_day = event.is_all_day(),
            "on the calendar"
        );
    }

    let items = ha.todo_items(todo::GROCERIES).await?;
    let missing = items.iter().filter(|item| !item.is_completed()).count();
    tracing::info!(missing, "still to buy");

    if let Some(today) = ha
        .forecasts(weather::HOME, ForecastKind::Daily)
        .await?
        .first()
    {
        tracing::info!(
            condition = today.condition(),
            celsius = today.temperature(),
            "the forecast"
        );
    }
    Ok(())
}
// ANCHOR_END: typed_answers

// ANCHOR: commands
use crabode::client::command::GetConfig;
use crabode::serde_json::json;

async fn tell_the_house(ha: Ha) -> AutomationResult {
    let config = ha.command(&GetConfig).await?;
    tracing::info!(version = config.version, "Home Assistant");

    ha.fire_event("house_goodnight", json!({"by": "automation"}))
        .await?;

    let script = json!([{"event": "script_ran", "event_data": {"steps": 1}}]);
    let run = ha.execute_script(script).await?;
    tracing::info!(sent = run.was_sent(), "script");

    let outside = ha
        .render_template("{{ states('sensor.outdoor_temperature') }}")
        .await?;
    tracing::info!(%outside, "rendered");
    Ok(())
}
// ANCHOR_END: commands

#[cfg(test)]
mod tests {
    use crabode::answer::{CalendarEvent, Forecast};
    use crabode::jiff::civil::date;
    use crabode::testkit::{Level, Scenario, call, off, on, raw_state, reading};

    use super::*;

    // ANCHOR: typed_test
    #[tokio::test(start_paused = true)]
    async fn the_evening_makes_two_calls() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .state(light::KITCHEN, on())
            .state(light::LIVING_ROOM_CEILING, on())
            .automation("evening", evening)
            .start()
            .await;
        run.expect_calls([
            call(&light::PORCH.turn_on().brightness_pct(40).transition(2.0)),
            call(&[light::KITCHEN, light::LIVING_ROOM_CEILING].turn_off()),
        ]);
        run.finish().await;
    }
    // ANCHOR_END: typed_test

    // ANCHOR: outcome_test
    #[tokio::test(start_paused = true)]
    async fn a_refusal_is_not_an_outcome_unknown() {
        let run = Scenario::new()
            .state(input_select::HOUSE_MODE, raw_state("Home"))
            .automation("good_night", good_night)
            .start()
            .await;
        run.refuse_next_call();
        run.set(input_select::HOUSE_MODE, raw_state("Night")).await;
        run.expect_warning("Home Assistant said no");
        run.expect_calls([call(
            &[light::BEDROOM, light::KITCHEN, light::PORCH].turn_off(),
        )]);
        run.finish().await;

        let run = Scenario::new()
            .state(input_select::HOUSE_MODE, raw_state("Home"))
            .automation("good_night", good_night)
            .start()
            .await;
        run.refuse_next_call_with("timeout", "the service took too long");
        run.set(input_select::HOUSE_MODE, raw_state("Night")).await;
        run.expect_warning("the lights may or may not be off");
        run.expect_calls([call(
            &[light::BEDROOM, light::KITCHEN, light::PORCH].turn_off(),
        )]);
        run.finish().await;
    }
    // ANCHOR_END: outcome_test

    // ANCHOR: unsupported_test
    #[tokio::test(start_paused = true)]
    async fn a_light_that_cannot_fade_is_not_asked_to() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .supports(light::PORCH, crabode::features::LightFeatures::EFFECT)
            .automation("fade_in", fade_in)
            .start()
            .await;
        run.expect_warning("does not support the field `transition`");
        run.expect_call(&light::PORCH.turn_on());
        run.finish().await;
    }
    // ANCHOR_END: unsupported_test

    // ANCHOR: rate_limit_test
    #[tokio::test(start_paused = true)]
    async fn a_loop_that_never_waits_is_stopped_after_a_hundred_calls() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .automation("blink_forever", blink_forever)
            .start()
            .await;
        run.expect_log(Level::ERROR, "too many service calls too fast");
        run.expect_warning("the automation calls services faster than its limit allows");
        run.expect_calls(std::iter::repeat_n(call(&light::PORCH.toggle()), 100));
        run.finish().await;
    }
    // ANCHOR_END: rate_limit_test

    // ANCHOR: by_hand_test
    #[tokio::test(start_paused = true)]
    async fn a_call_by_hand_is_the_same_message() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .automation("dim_by_hand", dim_by_hand)
            .start()
            .await;
        run.expect_call(&light::PORCH.turn_on().brightness_pct(40));
        run.finish().await;
    }
    // ANCHOR_END: by_hand_test

    // ANCHOR: ask_and_do_test
    #[tokio::test(start_paused = true)]
    async fn in_dry_run_a_call_is_logged_and_a_query_is_sent() {
        let run = Scenario::new()
            .state(light::PORCH, off())
            .todo_list(
                todo::GROCERIES,
                [TodoItem::new("Milk"), TodoItem::new("Eggs")],
            )
            .dry_run()
            .automation("ask_and_do", ask_and_do)
            .start()
            .await;
        run.expect_log(Level::INFO, ["turned on", "sent=false"]);
        run.expect_dry_call(&light::PORCH.turn_on());
        run.expect_dry_call(&todo::GROCERIES.get_items());
        run.expect_log(Level::INFO, "call_for_response is not sent in dry-run mode");
        run.expect_call(&todo::GROCERIES.get_items());
        run.expect_log(Level::INFO, ["on the list", "items=2"]);
        run.finish().await;
    }
    // ANCHOR_END: ask_and_do_test

    // ANCHOR: typed_answers_test
    #[tokio::test(start_paused = true)]
    async fn the_briefing_reads_typed_answers() {
        let noon = "2026-12-24T12:00:00Z".parse().unwrap();
        let run = Scenario::new()
            .state(calendar::FAMILY, off())
            .calendar(
                calendar::FAMILY,
                [CalendarEvent::new(
                    "Christmas Eve",
                    date(2026, 12, 24),
                    date(2026, 12, 25),
                )],
            )
            .todo_list(
                todo::GROCERIES,
                [
                    TodoItem::new("Milk"),
                    TodoItem::new("Eggs").completed_at(noon),
                ],
            )
            .forecast(
                weather::HOME,
                ForecastKind::Daily,
                [Forecast::new(noon)
                    .with_condition("snowy")
                    .with_temperature(-2.0)],
            )
            .supports(
                weather::HOME,
                crabode::features::WeatherFeatures::FORECAST_DAILY,
            )
            .starting_at(date(2026, 12, 24).at(9, 0, 0, 0), "Europe/Berlin")
            .automation("morning_briefing", morning_briefing)
            .start()
            .await;
        for _ in 0..3 {
            run.take_next_call();
        }
        run.expect_log(
            Level::INFO,
            ["on the calendar", "summary=Christmas Eve", "all_day=true"],
        );
        run.expect_log(Level::INFO, ["still to buy", "missing=1"]);
        run.expect_log(
            Level::INFO,
            ["the forecast", "condition=snowy", "celsius=-2.0"],
        );
        run.finish().await;
    }
    // ANCHOR_END: typed_answers_test

    // ANCHOR: commands_test
    #[tokio::test(start_paused = true)]
    async fn commands_reach_home_assistant() {
        let run = Scenario::new()
            .renders("{{ states('sensor.outdoor_temperature') }}", json!(4.5))
            .state(
                crate::generated::entities::sensor::OUTDOOR_TEMPERATURE,
                reading(4.5),
            )
            .automation("tell_the_house", tell_the_house)
            .start()
            .await;
        run.expect_fired_event("house_goodnight", json!({"by": "automation"}));
        run.expect_fired_event("script_ran", json!({"steps": 1}));
        run.expect_log(Level::INFO, ["rendered", "outside=4.5"]);
        run.finish().await;
    }
    // ANCHOR_END: commands_test
}
