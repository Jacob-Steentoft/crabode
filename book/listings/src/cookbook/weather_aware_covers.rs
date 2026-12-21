//! "Weather-aware covers".

// ANCHOR: weather_aware_covers
use crabode::answer::ForecastKind;
use crabode::jiff::civil::time;
use crabode::prelude::*;

use crate::generated::entities::cover;
use crate::generated::entities::weather::{self, Weather};
use crate::generated::prelude::*;

const BLINDS: Cover = cover::LIVING_ROOM_BLINDS;
const HOME: Weather = weather::HOME;
const HOT: f64 = 24.0;
const CLOUDY_FOR: Duration = Duration::from_secs(10 * 60);

async fn sun_blinds(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_for_time(time(10, 0, 0, 0)).await;

        let forecasts = ha.forecasts(HOME, ForecastKind::Daily).await?;
        let hot_and_sunny = forecasts.first().is_some_and(|today| {
            today.condition() == Some("sunny") && today.temperature().is_some_and(|t| t >= HOT)
        });
        if !hot_and_sunny {
            continue;
        }

        ha.call(&BLINDS.set_cover_position(30)).await?;
        tokio::select! {
            () = ha
                .wait_until(HOME.is(|weather| weather.state() != "sunny"))
                .for_at_least(CLOUDY_FOR) => {}
            _ = ha.wait_for_time(time(19, 0, 0, 0)) => {}
        }
        ha.call(&BLINDS.open_cover()).await?;
    }
}
// ANCHOR_END: weather_aware_covers

#[cfg(test)]
mod tests {
    use crabode::answer::Forecast;
    use crabode::features::CoverFeatures;
    use crabode::jiff::civil::date;
    use crabode::testkit::{Scenario, call, raw_state};

    use super::*;
    use crate::generated::services::weather::GetForecastsType;

    fn asked() -> ServiceCall {
        call(&HOME.get_forecasts(GetForecastsType::Daily))
    }

    fn scenario(condition: &str, celsius: f64) -> Result<Scenario, crabode::jiff::Error> {
        let today = date(2026, 6, 22).at(12, 0, 0, 0).in_tz("Europe/Berlin")?;
        let forecast = Forecast::new(today.timestamp())
            .with_condition(condition)
            .with_temperature(celsius);
        Ok(Scenario::new()
            .starting_at(date(2026, 6, 22).at(9, 0, 0, 0), "Europe/Berlin")
            .state(HOME, raw_state("sunny"))
            .state(BLINDS, raw_state("open"))
            .supports(BLINDS, CoverFeatures::OPEN | CoverFeatures::SET_POSITION)
            .forecast(HOME, ForecastKind::Daily, [forecast])
            .automation("sun_blinds", sun_blinds))
    }

    // ANCHOR: weather_aware_covers_test
    #[tokio::test(start_paused = true)]
    async fn the_blinds_close_on_a_hot_sunny_day_and_open_when_the_weather_turns()
    -> Result<(), crabode::jiff::Error> {
        let run = scenario("sunny", 27.0)?.start().await;

        run.advance(Duration::from_secs(3600)).await;
        run.expect_calls([asked(), call(&BLINDS.set_cover_position(30))]);

        run.set(HOME, raw_state("cloudy")).await;
        run.advance(CLOUDY_FOR).await;
        run.expect_call(&BLINDS.open_cover());

        run.finish().await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_blinds_open_in_the_evening_when_the_sun_stays() -> Result<(), crabode::jiff::Error>
    {
        let run = scenario("sunny", 27.0)?.start().await;

        run.advance(Duration::from_secs(3600)).await;
        run.expect_calls([asked(), call(&BLINDS.set_cover_position(30))]);
        run.advance(Duration::from_secs(9 * 3600 - 1)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&BLINDS.open_cover());

        run.finish().await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_cool_day_leaves_the_blinds_alone() -> Result<(), crabode::jiff::Error> {
        let run = scenario("sunny", 18.0)?.start().await;

        run.advance(Duration::from_secs(3600)).await;
        run.expect_call(&asked());
        run.expect_nothing_for(Duration::from_secs(11 * 3600)).await;

        run.finish().await;
        Ok(())
    }
    #[tokio::test(start_paused = true)]
    async fn a_passing_cloud_does_not_open_the_blinds() -> Result<(), crabode::jiff::Error> {
        let run = scenario("sunny", 27.0)?.start().await;
        run.advance(Duration::from_secs(3600)).await;
        run.expect_calls([asked(), call(&BLINDS.set_cover_position(30))]);

        run.set(HOME, raw_state("cloudy")).await;
        run.advance(Duration::from_secs(5 * 60)).await;
        run.set(HOME, raw_state("sunny")).await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;

        run.finish().await;
        Ok(())
    }
    // ANCHOR_END: weather_aware_covers_test
}
