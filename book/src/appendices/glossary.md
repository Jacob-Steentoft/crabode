# Appendix A: Glossary

The words of Home Assistant and of crabode that the book uses, in alphabetical order, each with a line and the page that explains it.

**Action.** What an automation does: a call of a service, a wait, a choice. Home Assistant used to call a service call a "service"; its YAML now writes `action:`.
In crabode it is a statement: [Coming from YAML](../from-yaml.md).

**Administrator.** A Home Assistant user with all rights. Subscribing to Home Assistant's own triggers needs the token of one; the rest of crabode does not.
[Triggers and events](../concepts/triggers-and-events.md).

**App.** A program that Home Assistant's Supervisor runs next to it, in a container, formerly called an *add-on*. A crabode program can be one.
[Running it](../running.md).

**Area.** A place of the house, such as the porch or the kitchen, that devices and entities belong to. crabode-codegen writes a module for each.
[Areas, floors and labels](../concepts/areas-floors-labels.md).

**Attribute.** A named value that comes with a state: the brightness of a light, the unit of a sensor. [Entities and states](../concepts/entities-and-states.md).

**Automation (Home Assistant).** A rule in YAML or in the editor: triggers, conditions, actions and a mode. [Coming from YAML](../from-yaml.md).

**Automation (crabode).** An `async fn` that takes an [`Ha`] and returns an [`AutomationResult`], registered with `Runtime::builder().automation(name, function)`.
[The life of a program](../concepts/life-of-a-program.md).

**Backoff.** The pause before an automation that failed is started again, and before the program connects again. [The life of a program](../concepts/life-of-a-program.md).

**Broker.** The MQTT server that a program and Home Assistant exchange messages through. Mosquitto is the usual one. [Entities of your own (MQTT)](../mqtt.md).

**Cache (state cache).** The runtime's copy of every state, kept up to date from Home Assistant. A read of a state is a read of it, not a question. [Entities and states](../concepts/entities-and-states.md).

**Cancel safety.** Whether a future that is dropped before it completes loses something. The waits of crabode lose at most a hold in progress.
[Doing several things](../concepts/several-things.md).

**Condition.** A question about states that is true or false at any moment: `PORCH.on()`. A [`Condition`] is a value you can check with `ha.holds`, wait for with
`wait_until`, and combine with `all`, `any` and `not`. [Conditions](../concepts/conditions.md).

**Context.** The id that Home Assistant gives each service call and writes into every state the call changes, with the parent context if another action caused it.
It is how `is_own` tells your changes from someone else's. [Triggers and events](../concepts/triggers-and-events.md).

**Cooldown.** A small type that lets one thing through per period: `if cooldown.ready()`. [Waiting](../concepts/waiting.md).

**Device.** A physical or virtual thing that has entities, such as a motion sensor with its motion and battery entities.

**Dry run.** The mode where an automation's service calls are logged and not sent. Set for each automation. [The life of a program](../concepts/life-of-a-program.md).

**Edge and level.** A level is a condition that is true now. An edge is the moment it becomes true. `wait_until` waits for the level (and returns at once if it holds),
`wait_until_next` for the next edge. [Waiting](../concepts/waiting.md).

**Entity.** One thing in Home Assistant that has a state: a light, a sensor, a person, a helper. [Entities and states](../concepts/entities-and-states.md).

**Entity id.** The name of an entity, `domain.object_id`, such as `light.porch`. In crabode an [`EntityId`] is checked when it is written down, and the generated
code has a constant for each. [Generating your home](../getting-started/generating-your-home.md).

**Event.** A message on Home Assistant's event bus (`doorbell_pressed`). Also an **`event` entity**, which shows when and how it last fired, such as a button.
[Triggers and events](../concepts/triggers-and-events.md).

**Feature (of an entity).** What an entity can do, as a set of flags in its `supported_features`: a cover that can be set to a position, a thermostat that has a target
temperature. A generated service call is checked against them before it is sent. [Service calls](../concepts/service-calls.md).

**Feature (cargo).** A switch of a crate that adds code: `mqtt`, `testing`, `rustls`. [Appendix C](cargo-features.md).

**Firing.** One time a trigger fired, with what Home Assistant says about it. [Triggers and events](../concepts/triggers-and-events.md).

**Floor.** A level of the house, that areas belong to. [Areas, floors and labels](../concepts/areas-floors-labels.md).

**Generated code.** The Rust that `crabode-codegen generate` writes from a snapshot of your home: constants for entities, areas, floors and labels, and a type for each service.
[Generating your home](../getting-started/generating-your-home.md).

**Generation.** One connection to Home Assistant, and the automations that run on it. When the connection ends the generation ends, every automation of it is cancelled, and
the next generation starts them again from the top with fresh states. [The life of a program](../concepts/life-of-a-program.md).

**`Ha`.** The value an automation is given: it reads states, waits, calls services, and holds the store. [`Ha`] on docs.rs.

**Handle.** A value of a type such as `Light`, `BinarySensor` or `Sensor<f64>` that names one entity and knows what can be asked and done with its domain.
A handle is `Copy`. [Entities and states](../concepts/entities-and-states.md).

**Helper.** An entity that you make in Home Assistant yourself, such as an `input_boolean` or an `input_select`.

**Integration.** The part of Home Assistant that gives it entities from a kind of device or service.

**Label.** A tag that entities, devices and areas can carry. [Areas, floors and labels](../concepts/areas-floors-labels.md).

**`Lagged`.** What a stream reports when it fell so far behind that some of its items were dropped, with the number. [`Lagged`] on docs.rs.

**Long-lived access token.** The secret that lets a program use Home Assistant's API as a user, made in the user's profile. [Installation](../getting-started/installation.md).

**Mode.** The setting of a YAML automation that says what happens when it is triggered again while it runs: `single`, `restart`, `queued`, `parallel`. In crabode it is the shape
of the code. [Coming from YAML](../from-yaml.md).

**Outcome.** What a successful call returns: it says whether the call was sent or only logged (dry run). [Service calls](../concepts/service-calls.md).

**Prelude.** `crabode::prelude::*`, the names nearly every automation uses. Not the same as `generated::prelude::*`, which brings the services of your home as methods of the handles.
[Appendix B](compiler-errors.md).

**Reading.** What you get when you read a state: a value, or the reason there is none (missing, not loaded, unavailable, unknown, malformed). [Entities and states](../concepts/entities-and-states.md).

**Run (test kit).** The automation under test while it runs: you change states, move the clock and check the calls. [Testing](../testing.md).

**Runtime.** The part of crabode that connects to Home Assistant, runs the automations and starts them again. [The life of a program](../concepts/life-of-a-program.md).

**Scenario.** A test: the home before it starts, and the automations. `Scenario::new().state(...).automation(...).start().await` gives a Run. [Testing](../testing.md).

**Script.** A sequence of actions in Home Assistant that you can run by name. A `script` entity has `turn_on`. [Service calls](../concepts/service-calls.md).

**Service.** A thing you can ask Home Assistant to do, `light.turn_on`. In crabode a generated service is a type with a method for each field. [Service calls](../concepts/service-calls.md).

**Snapshot.** The file `crabode-codegen fetch` writes: what your Home Assistant has (entities, areas, services). `generate` reads it. It holds no live values.
[Generating your home](../getting-started/generating-your-home.md).

**State.** What an entity shows now: a text such as `on` or `21.5`, with attributes. [Entities and states](../concepts/entities-and-states.md).

**Store.** A small key-value file of the program, for what an automation must remember across restarts. [Remembering](../concepts/remembering.md).

**Supervisor.** The part of Home Assistant OS and Supervised installations that runs apps. It gives an app its token or socket. [Running it](../running.md).

**Target.** What a service acts on: entities, areas, floors or labels. [Service calls](../concepts/service-calls.md).

**Template.** A piece of Jinja that Home Assistant renders to a value. In crabode a closure is usually the better tool, and `render_template` asks Home Assistant for the rest.
[Coming from YAML](../from-yaml.md).

**Test kit.** `crabode::testkit`: scenarios on a paused clock against a fake Home Assistant. [Testing](../testing.md).

**Trigger.** What starts a YAML automation. In crabode you wait for it, or subscribe to Home Assistant's own triggers. [Triggers and events](../concepts/triggers-and-events.md).

**Typed state.** The state of an entity read as the Rust type of its domain: a `LightState` with `brightness_percent()`, a `SensorState<f64>` with a number.
[Entities and states](../concepts/entities-and-states.md).

**Wait.** A future from `wait_until` or `wait_until_next`, which can be told to hold (`for_at_least`) and can be raced in a `select!`. [Waiting](../concepts/waiting.md).

**Watch.** A follower of some entities: their view, and every change to them one at a time. [Waiting](../concepts/waiting.md).

**WebSocket API.** The way crabode talks to Home Assistant: one connection for states, events and service calls. `crabode-client` speaks it.

**Zone.** A place on the map, such as `zone.home`, that persons and device trackers can be in. [Conditions](../concepts/conditions.md).

[`Ha`]: https://docs.rs/crabode/latest/crabode/ha/struct.Ha.html
[`AutomationResult`]: https://docs.rs/crabode/latest/crabode/runtime/type.AutomationResult.html
[`Condition`]: https://docs.rs/crabode/latest/crabode/condition/struct.Condition.html
[`EntityId`]: https://docs.rs/crabode/latest/crabode/entity/struct.EntityId.html
[`Lagged`]: https://docs.rs/crabode/latest/crabode/struct.Lagged.html
