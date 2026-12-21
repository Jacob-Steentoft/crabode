# Appendix B: Compiler errors

crabode is built so that a wrong automation does not compile. The errors below are the ones you will meet first. Each one has the code that
causes it, the key line of what `rustc` says, the same code made right, and what to do. The code is in the book's crate, and
the failing code is a `compile_fail` doctest there with its error code, so the error you read here is the one the compiler gives.
The console blocks show only the key lines, and a type is shown by its name: rustc prints its full path
(`crabode_book_listings::generated::services::light::TurnOn` in this book, `generated::services::light::TurnOn` in your project).

## A field the service does not have

```rust,compile_fail
{{#include ../../listings/compile_fail/brightness_percent.rs:brightness_percent}}
```

```console
error[E0599]: no method named `brightness_percent` found for struct `TurnOn` in the current scope
help: there is a method `brightness_pct` with a similar name
```

A generated service is a type with one method for each field that Home Assistant describes for it, so a field it does not have is a
method that does not exist. The compiler suggests the closest name. The same call with the field `light.turn_on` has:

```rust
{{#rustdoc_include ../../listings/compile_fail/brightness_pct.rs:brightness_pct}}
```

**What to do:** read the methods of the service in your `generated/services.rs`, or in the editor's completion list. The fields
come from your Home Assistant and its release: a field that a newer release added is there after you generate again
([Generating your home](../getting-started/generating-your-home.md)).

## A field of the wrong type

```rust,compile_fail
{{#include ../../listings/compile_fail/field_of_wrong_type.rs:field_of_wrong_type}}
```

```console
error[E0277]: the trait bound `f64: From<&str>` is not satisfied
```

`brightness_pct` takes a number. The generator gives each field the Rust type of its Home Assistant selector (a number, text, a
duration, a choice that is an `enum`), and a method that takes `impl Into<f64>` accepts the number types that convert to an `f64`, and nothing else.
The twin is the call of the previous section: `brightness_pct(80)`.

**What to do:** give the type the method asks for. For a field of a choice, use its `enum` (`GetForecastsType::Daily`).

## A service that the entity's domain does not have

```rust,compile_fail
{{#include ../../listings/compile_fail/wrong_service_for_domain.rs:wrong_service_for_domain}}
```

```console
error[E0599]: the method `set_cover_position` exists for struct `Light`, but its trait bounds were not satisfied
```

`set_cover_position` is a method of every handle that is a cover (and of a list of covers), and a light is not one. The twin:

```rust
{{#rustdoc_include ../../listings/compile_fail/right_service_for_domain.rs:right_service_for_domain}}
```

The same mistake with the service's own type, which has the target as an argument, is a different error:

```rust,compile_fail
{{#include ../../listings/compile_fail/builder_for_wrong_domain.rs:builder_for_wrong_domain}}
```

```console
error[E0277]: `TurnOn` cannot be aimed at `Switch`
```

```rust
{{#rustdoc_include ../../listings/compile_fail/builder_for_right_domain.rs:builder_for_right_domain}}
```

**What to do:** call the service of the entity's own domain. When Home Assistant describes the service for other domains too, the message says how: pass the entity's id
(`.id()`), which every service with a target accepts.
[Service calls](../concepts/service-calls.md) says what a target can be.

## A condition that the domain does not have

```rust,compile_fail
{{#include ../../listings/compile_fail/condition_of_wrong_domain.rs:condition_of_wrong_domain}}
```

```console
error[E0599]: no method named `on` found for struct `Cover` in the current scope
help: there is a method `open` with a similar name
```

A condition is a method of the handle, so a question that makes no sense for the domain is not there: a cover is open or closed, not on.
The twin asks what a cover can be asked:

```rust
{{#rustdoc_include ../../listings/compile_fail/condition_of_right_domain.rs:condition_of_right_domain}}
```

**What to do:** look up the domain in the table of [Conditions](../concepts/conditions.md). For a question that is not in the table, `is(closure)`
and `state_is("text")` work on every handle.

## The generated prelude is not imported

```rust,compile_fail
{{#include ../../listings/compile_fail/missing_prelude.rs:missing_prelude}}
```

```console
error[E0599]: no method named `turn_on` found for struct `Light` in the current scope
help: trait `LightExt` which provides `turn_on` is implemented but not in scope; perhaps you want to import it
help: there is a method `turn_off` with a similar name
```

The services of a domain are methods of its handles through traits in `generated::prelude`, and a trait must be in scope to use its methods.
The first `help` names the trait; one line brings all of them. (The second `help`, a method called `turn_off`, is wrong: it is a different service.)

```rust
{{#rustdoc_include ../../listings/compile_fail/with_prelude.rs:with_prelude}}
```

**What to do:** `use crate::generated::prelude::*;` (the path of your `generated` module) in every file that calls a service.

## A future that is not `Send`

```rust,compile_fail
{{#include ../../listings/compile_fail/future_not_send.rs:future_not_send}}
```

```console
error: future cannot be sent between threads safely
note: future is not `Send` as this value is used across an await
```

This error has no code. The runtime runs every automation as a task of Tokio, which may move it from one thread to another, so the future of an automation must be
`Send`, and a value that is held across an `await` is part of it. An `Rc` is not `Send`. The twin keeps a plain number instead:

```rust
{{#rustdoc_include ../../listings/compile_fail/future_send.rs:future_send}}
```

**What to do:** the message points at the value and at the `await`. Use `Arc` instead of `Rc`, `std::sync::Mutex` instead of `RefCell`,
or let the value go (end its block, or `drop` it) before the `await`.

## A `?` in a function that does not return a `Result`

```rust,compile_fail
{{#include ../../listings/compile_fail/question_mark_in_unit_fn.rs:question_mark_in_unit_fn}}
```

```console
error[E0277]: the `?` operator can only be used in an async function that returns `Result` or `Option` (or another type that implements `FromResidual`)
```

`ha.call(...)` returns a `Result` and the `?` passes an error up, so the function has to return one. An automation returns
[`AutomationResult`]:

```rust
{{#rustdoc_include ../../listings/compile_fail/question_mark_in_result_fn.rs:question_mark_in_result_fn}}
```

**What to do:** return `AutomationResult` (from `crabode::prelude`) and end with `Ok(())`.

## The last line is not `Ok(())`

```rust,compile_fail
{{#include ../../listings/compile_fail/missing_ok.rs:missing_ok}}
```

```console
error[E0308]: `?` operator has incompatible types
expected `Result<(), Box<dyn Error + Send + Sync>>`, found `Outcome`
```

Without the semicolon the value of `ha.call(...).await?` is the last expression, and it is an `Outcome`, not a `Result`. End the call with `;` and
the function with `Ok(())`:

```rust
{{#rustdoc_include ../../listings/compile_fail/with_ok.rs:with_ok}}
```

**What to do:** read "expected ..., found ..." as the compiler's way to say what the function promised and what the last line gives.

## Errors of the other kind

Not everything is a compile error. A `call` that fails at run time is a `Result::Err` with a [`ServiceError`] that says why: the entity lacks a
feature the service needs (refused before it is sent), the call limit, the connection, or Home Assistant's refusal
([Service calls](../concepts/service-calls.md)). And an automation that returns an error is logged and started again after a backoff
([The life of a program](../concepts/life-of-a-program.md)).

[`AutomationResult`]: https://docs.rs/crabode/latest/crabode/runtime/type.AutomationResult.html
[`ServiceError`]: https://docs.rs/crabode/latest/crabode/call/struct.ServiceError.html
