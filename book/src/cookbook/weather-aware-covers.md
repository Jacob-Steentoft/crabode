# Weather-aware covers

At ten in the morning, read the day's forecast. On a hot, sunny day, close the living room blinds to 30 %, and open
them again when the weather turns or at seven in the evening, whichever is first.

```rust
{{#rustdoc_include ../../listings/src/cookbook/weather_aware_covers.rs:weather_aware_covers}}
```

## How it works

- [`Ha::forecasts`] asks the weather entity for one kind of forecast, [`ForecastKind::Daily`] here, and reads the answer
  into a list of typed [`Forecast`]s. Like the calendar's events, it only reads, so it works in dry-run mode.
- `forecasts.first()` is today's forecast. `condition()` is the text of the forecast (`sunny`, `cloudy`, `rainy`...) and
  `temperature()` the high of the day, both an `Option`, because a forecast need not have them.
- On a day that is not hot and sunny the loop goes round and waits for tomorrow's ten o'clock.
- `set_cover_position(30)` moves the blinds to 30 % open. Then [`tokio::select!`] waits for the first of two things:
  the weather entity stops saying `sunny` (`HOME.is(...)` is a condition made of a closure over the typed state), or
  19:00.
- `open_cover()` opens them either way.
- The weather must stay non-sunny for ten minutes ([`for_at_least`]), so one passing cloud does not reopen the blinds for the day.
- A reconnect while the blinds are closed starts the automation again at the top: the blinds then stay closed until tomorrow, because the opening step is lost.
  Decide from `ha.now()` and the state of the cover at the start if you need that to hold.

> **Note:** The generated builder checks the features of the cover before it sends the call:
> `cover.set_cover_position` needs `SET_POSITION`, and `open_cover` needs `OPEN`. Blinds that do not report them
> are refused in the automation. The test gives the fake cover both features with [`supports`]. The weather entity
> is a different matter: `Ha::forecasts` builds its call by hand, with no feature to check, and Home Assistant refuses a kind that the
> entity does not forecast.

## The tests

A forecast is built with [`Forecast::new`] and its `with_` methods, and given to the scenario with [`Scenario::forecast`]. The test
expects the question too (`weather.get_forecasts`) because a query is a service call that the kit records.

```rust
{{#rustdoc_include ../../listings/src/cookbook/weather_aware_covers.rs:weather_aware_covers_test}}
```

Three days: a hot sunny one where the weather turns at some point, a hot sunny one where it stays sunny and the blinds open at
19:00, and a cool one, where only the question is asked.

## Variations

- **Tomorrow's forecast.** `forecasts.get(1)` is the next day, and the hourly forecast, [`ForecastKind::Hourly`], has one
  entry per hour, each with `at()` and `is_daytime()`.
- **Wind.** `today.wind_speed()` closes an awning at a strong wind in the same way.
- **The sun's elevation.** The condition `sun::SUN.above_horizon()` and the attribute `elevation` of `sun.sun` are
  the live alternative to a forecast.
- **Several covers.** A list of cover handles is a target: `set_cover_position(30)` works on an array such as `[BLINDS, OTHER_BLINDS]`, as a service of
  the light domain works on an array of lights.

[`Ha::forecasts`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html#method.forecasts
[`ForecastKind::Daily`]: https://docs.rs/crabode/latest/crabode/answer/enum.ForecastKind.html#variant.Daily
[`ForecastKind::Hourly`]: https://docs.rs/crabode/latest/crabode/answer/enum.ForecastKind.html#variant.Hourly
[`Forecast`]: https://docs.rs/crabode/latest/crabode/answer/struct.Forecast.html
[`tokio::select!`]: https://docs.rs/tokio/latest/tokio/macro.select.html
[`supports`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.supports
[`Forecast::new`]: https://docs.rs/crabode/latest/crabode/answer/struct.Forecast.html#method.new
[`Scenario::forecast`]: https://docs.rs/crabode/latest/crabode/testkit/scenario/struct.Scenario.html#method.forecast
[`for_at_least`]: https://docs.rs/crabode/latest/crabode/wait/struct.Wait.html#method.for_at_least
