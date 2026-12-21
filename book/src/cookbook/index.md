# Cookbook

Each recipe is one automation that people write often, in the book's fictional house. A recipe gives the problem, the
code, a short walk through it, and a test. The code on every page is code of the book's own crate,
`book/listings`, compiled and tested together with the rest of the workspace, so what you read here builds
and passes.

| Recipe | What it shows |
|---|---|
| [A motion light with a manual override](motion-light.md) | A light that follows a motion sensor and leaves the light alone once someone switched it by hand. |
| [Lights at sunset](lights-at-sunset.md) | Lights on before sunset, off at a fixed time. |
| [A door left open](door-left-open.md) | A notification after five minutes, again every ten, and one when the door closes. |
| [Presence](presence.md) | What to do when everybody has left, and when the first one comes home. |
| [House modes](house-modes.md) | A whole house that follows `input_select.house_mode`. |
| [A thermostat schedule](thermostat-schedule.md) | Temperatures by time of day and day of the week, right across a change to summer time. |
| [A low-battery report](low-battery.md) | One message a day that lists every battery below a limit. |
| [Debouncing a flappy sensor](debounce.md) | Acting only on a state that has held for a while. |
| [Acting on a button](button-trigger.md) | A press and a long press of a button that is an `event` entity. |
| [A morning routine from a calendar](morning-routine.md) | A routine that starts earlier when the day's first event is early, and not at all on a day off. |
| [Weather-aware covers](weather-aware-covers.md) | Blinds that close on a hot, sunny day, from the forecast. |

## How to use a recipe

1. **Copy the listing** into a file of your project, with the `use` lines at its top.
2. **Swap the entities.** The recipes name the entities of the book's house (`light::HALL`,
   `binary_sensor::HALL_MOTION`). Your own `generated` folder has your entities under the same kind of names, and a name that
   does not exist is a compile error, which is the quickest way to find every place that needs your own.
   The recipes import `crate::generated::...`; in your project `generated` is wherever you mounted it
   (see [Generating your home](../getting-started/generating-your-home.md)).
3. **Keep the test.** Change the entities in it as well. A test is the best proof that the copy still does
   what the recipe says, and the first thing to change when you change the behaviour.
4. **Register it** with `Runtime::builder().automation("name", function)`, and switch it live when you have
   read its log in dry run (see [Running it](../running.md)).

Every recipe has the same shape: an `async fn` that takes an [`Ha`] and returns an [`AutomationResult`], and a test
that runs it on a paused clock against a fake Home Assistant. [Testing](../testing.md) explains the test
kit; [Concepts](../concepts/index.md) explains the parts the recipes use.

> **Note:** A few recipes send a notification. The book's house has no `notify` service, so they call one
> by hand with a [`ServiceCall`] (`ServiceCall::new("notify", "mobile_app_alex_phone")`). A call written by hand works for
> any service, also one that the snapshot of your house does not know.

[`Ha`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html
[`AutomationResult`]: https://docs.rs/crabode/latest/crabode/runtime/type.AutomationResult.html
[`ServiceCall`]: https://docs.rs/crabode/latest/crabode/service/struct.ServiceCall.html
