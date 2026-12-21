# The Rust and the Home Assistant you need

You do not have to know everything about Rust, or everything about Home Assistant, to use this book. This page lists the little you do need, with a link to where it is taught properly. Read the half that is new to you. When you have read it you will know which ideas the book takes for granted, and where to read about them.

## The Rust you need

You should have written a small Rust program before: `cargo new`, `cargo run` and a few lines of your own. If you have not, read [the first three chapters of _The Rust Programming Language_](https://doc.rust-lang.org/book/ch01-03-hello-cargo.html) first, up to and including [the guessing game](https://doc.rust-lang.org/book/ch02-00-guessing-game-tutorial.html) of chapter 2. The book you are reading borrows its tutorial from there.

Beyond that, you need these few ideas:

- **Functions and constants** ([chapter 3](https://doc.rust-lang.org/book/ch03-03-how-functions-work.html)). An automation is a function. Entities are constants: `const PORCH: Light = light::PORCH;`.
- **`Option` and `Result`** ([`Option` in chapter 6](https://doc.rust-lang.org/book/ch06-01-defining-an-enum.html), [`if let` in chapter 6](https://doc.rust-lang.org/book/ch06-03-if-let.html)). Reading a sensor gives something that may have no value, and `if let Some(value) = ...` is how you take the value when there is one. A call to Home Assistant can fail, and that is a `Result`.
- **The `?` operator** ([chapter 9](https://doc.rust-lang.org/book/ch09-02-recoverable-errors-with-result.html)). `ha.call(...).await?` means "if this failed, stop this function and return the error". An automation returns a `Result`, so the error leaves the automation, and the runtime logs it and starts the automation again.
- **Modules and `use`** ([chapter 7](https://doc.rust-lang.org/book/ch07-00-managing-growing-projects-with-packages-crates-and-modules.html)). `mod generated;` mounts the generated code as a module of your program, and `use generated::entities::light;` brings a name of it into scope.
- **Traits** ([chapter 10](https://doc.rust-lang.org/book/ch10-02-traits.html)). `PORCH.turn_on()` is a method that exists only while a trait is in scope: `use generated::prelude::*;` brings in the traits that give the entity handles their service methods. If a method you expect is "not found", a missing `use` is the first thing to look for.
- **Tests** ([chapter 11](https://doc.rust-lang.org/book/ch11-01-writing-tests.html)). A function marked `#[test]` is a test, `cargo test` runs them, and tests usually sit in a `#[cfg(test)] mod tests` next to the code they test.

### async and await

This is the one part of Rust that [The Rust Programming Language](https://doc.rust-lang.org/book/ch17-00-async-await.html) treats late (chapter 17) and that crabode uses from the first line. All you need is the idea.

A function marked `async` does not run when you call it. It returns a _future_: a value that stands for the work that is yet to be done. The work happens when something `.await`s the future. `.await` means "wait here for this to finish, and let the rest of the program run meanwhile". That is how one program can have an automation that waits two minutes for the motion to stop, and another that waits for the sun to set, without a thread for each: waiting costs almost nothing.

The thing that runs futures is called a runtime. crabode uses Tokio, and `#[tokio::main]` on `main` starts it. Everything that crabode does while it waits (for a state, for a time, for Home Assistant's answer to a service call) is an `.await`, so your automations are made of a few lines of `.await` and plain Rust between them.

Three things follow from this, and the book comes back to each of them:

- You can only `.await` inside an `async` function. The error you get from forgetting is clear: it says that `await` is only allowed inside `async` functions.
- A future that is never awaited never runs. The compiler warns about it.
- When an automation is stopped (because the connection broke, or Home Assistant restarted), it is stopped at an `.await`. [Doing several things](../concepts/several-things.md) and [The life of a program](../concepts/life-of-a-program.md) say what that means for your code.

If you want to read more, the [Tokio tutorial](https://tokio.rs/tokio/tutorial) is the best place to start. You do not need it to finish this book.

## The Home Assistant you need

If you have used Home Assistant, you know most of this already; read it to see the words that the book uses. If you are a programmer who has not, this is the tour. Home Assistant's own [concepts and terminology](https://www.home-assistant.io/getting-started/concepts-terminology/) page tells it at more length.

- **Entities.** Everything in Home Assistant that has a state is an _entity_: a light, a temperature sensor, a door sensor, a person, the sun. Each has an id of the form `domain.name`, such as `light.porch`. The part before the dot is its _domain_, which says what kind of thing it is and what can be done to it.
- **States.** An entity's _state_ is a short piece of text: `on` or `off` for a light, `22.5` for a temperature, `home` for a person. Two states are special: `unavailable` (the device cannot be reached) and `unknown` (there is no value yet). [Home Assistant's state object](https://www.home-assistant.io/docs/configuration/state_object/) is described in its documentation. crabode reads the text into a typed value for you, and tells you when there is none.
- **Attributes.** Besides its state, an entity has _attributes_: more values that belong with it. A light that is on has a `brightness`, a thermostat has a `temperature` it is aiming for, and the sun has the time of its next sunset. An attribute is read from the state, and it can be missing.
- **Services.** A _service_ is something that you ask Home Assistant to do: `light.turn_on`, `climate.set_temperature`, `notify.mobile_app_alex_phone`. Each has a domain, a name and _fields_ (data that goes with it, such as `brightness_pct: 80`). Home Assistant now calls them _actions_ in its user interface; the API and this book say _service_. See [Home Assistant's page on performing actions](https://www.home-assistant.io/docs/scripts/perform-actions/).
- **Targets, areas, floors and labels.** A service is aimed at a _target_: some entities, or all the entities of an _area_ ([areas](https://www.home-assistant.io/docs/organizing/areas/): rooms and places such as the porch or the kitchen), of a _floor_ ([floors](https://www.home-assistant.io/docs/organizing/floors/)), or with a _label_ ([labels](https://www.home-assistant.io/docs/organizing/labels/)).
- **Events and triggers.** Home Assistant also fires _events_ and has its own _triggers_ (a device trigger, a webhook, the sun setting). Most of what you do in this book is wait for a state to change instead. [Triggers and events](../concepts/triggers-and-events.md) comes later.
- **Automations.** An [automation](https://www.home-assistant.io/docs/automation/) in Home Assistant has triggers, conditions and actions. A crabode automation does the same job in a different shape: a function that waits for something, checks something and calls a service. [Coming from YAML](../from-yaml.md) shows how the parts map.
- **The WebSocket API and the token.** A program talks to Home Assistant over its [WebSocket API](https://developers.home-assistant.io/docs/api/websocket/), logged in with a [long-lived access token](https://www.home-assistant.io/docs/authentication/). crabode does that for you; the token is the only thing you provide.

The book's names for these are in the [glossary](../appendices/glossary.md).

## Summary

- For Rust you need the basics of Cargo, `Option` and `Result`, `?`, modules, traits and tests, and the idea of `async` and `.await`. Each has a chapter in _The Rust Programming Language_; async is chapter 17.
- For Home Assistant you need entities (with ids like `light.porch`), states (text, with `unavailable` and `unknown`), attributes, services with fields, and targets (entities, areas, floors, labels).
- Everything else is taught where it is first used.

Next: [the tutorial](../tutorial.md).
