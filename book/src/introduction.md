# Introduction

This book teaches you to write your Home Assistant automations as a Rust program with crabode. By the end you will be able to write an automation as an async function, have the compiler check it against your own home, test it without a running Home Assistant, and run it next to the Home Assistant it controls.

## What crabode is

crabode is a set of Rust crates. A program that uses it connects to Home Assistant over its [WebSocket API](https://developers.home-assistant.io/docs/api/websocket/), keeps a copy of every entity's state, and runs your automations. An automation is an `async` function that is given an [`Ha`](https://docs.rs/crabode/latest/crabode/struct.Ha.html): a handle with which it reads states, waits for conditions and calls services.

Here is a porch light that turns on with motion and off after two minutes without it. The book builds it in [the tutorial](tutorial.md):

```rust
{{#rustdoc_include ../listings/examples/porch_light.rs:porch_light}}
```

The porch light, the motion sensor and the `brightness_pct` field of the service are not typed by hand. A command called `crabode-codegen` reads your Home Assistant and writes Rust for what it has: a constant for each entity, a type for each service, and a module for each area. If you misspell an entity or give a service a field it does not have, the program does not compile. [Generating your home](getting-started/generating-your-home.md) shows how.

The same program has a test, and the test needs no Home Assistant:

```rust
{{#rustdoc_include ../listings/examples/porch_light.rs:porch_light_test}}
```

The test kit runs the automation on a paused clock against a fake Home Assistant, so "off after two minutes" takes a few milliseconds, and the test says exactly which service calls must happen. [The tutorial](tutorial.md) goes through both listings line by line.

A new automation can also run in _dry run_: it reads real states and acts on them, but a service call is only written to the log. You switch it on for real once the log says what you expect.

## Compared with the other ways

There are good ways to automate Home Assistant already, and crabode does not replace them for everyone. This is what each is, and where crabode differs. It is meant to be fair; read each project's own documentation before you choose.

**YAML automations and the editor.** These are Home Assistant's own, and the right place to start. There is nothing to install and nothing to build, and the [automation editor](https://www.home-assistant.io/docs/automation/) is made for people who do not want to write code. YAML is checked when Home Assistant loads it, but whether the entities it names exist, and whether the automation does what you meant, you find out by running it in your home. Home Assistant has no built-in way to test an automation without your home. Once an automation needs state of its own, loops or many conditions, it tends to turn into long templates. crabode is for when you would rather write that as code, with a compiler and tests. [Coming from YAML](from-yaml.md) puts the two side by side.

**AppDaemon.** [AppDaemon](https://appdaemon.readthedocs.io/en/latest/) runs apps written in Python, as a Home Assistant add-on or on its own. It is mature, it has a large community and many examples, and Python is easy to start with. Python checks types and names while the program runs; crabode checks them when the program is built. The price is a compiler to wait for, and Rust to learn.

**NetDaemon.** [NetDaemon](https://netdaemon.xyz/) is the closest cousin: automations in C# on .NET, with code generated from your own Home Assistant so that entities and services are typed. If you already know C# and .NET, it is a good choice. crabode makes the same kind of promise in Rust, and a crabode program is one native binary.

**What crabode does not give you.** It is young: its version is 0.x, and a minor release (0.2 to 0.3) may change the API; the [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md) says what changed. It has no user interface and no add-on store. It is not an integration, so it adds no devices to Home Assistant by itself (the [MQTT chapter](mqtt.md) shows how a program adds entities of its own). A change to an automation means building and restarting the program. And you need to be comfortable with, or willing to learn, Rust.

## Who this book is for

There are two readers, and the book is written for both.

- **You know Home Assistant and are new to Rust.** You know what an entity, a state and a service are, and you have written automations in YAML. [The Rust and the Home Assistant you need](getting-started/primers.md) lists the few parts of Rust you need first and links to the chapters of [_The Rust Programming Language_](https://doc.rust-lang.org/book/) that teach them. You do not need to know async Rust beforehand.
- **You know Rust and are new to Home Assistant.** You can read a trait bound without a fright. The same page has a short tour of Home Assistant for programmers: entities, states, attributes, services and areas.

Either way, you need a Home Assistant that you can reach from the machine you work on, and a [long-lived access token](https://www.home-assistant.io/docs/authentication/) for it. [Installation](getting-started/installation.md) says what else.

## How to read it

Read the first two chapters in order. They are one thread: [Getting started](getting-started/index.md) installs the tools and generates the code of your home, and [the tutorial](tutorial.md) builds one automation, the porch light, from the first line to a version that runs live.

After that, use the book as you need it:

- [Concepts](concepts/index.md) explains the parts one at a time: states, conditions, waiting, service calls, time, areas, triggers, remembering, running several things at once, and what a running program does when Home Assistant restarts. Read it when you want to know _why_ something behaves as it does.
- [Testing](testing.md), [Entities of your own (MQTT)](mqtt.md) and [Running it](running.md) follow, one chapter each.
- The [cookbook](cookbook/index.md) is a reference: one page per common automation, each with the code and its test. Look for the one that is closest to what you want.
- [Coming from YAML](from-yaml.md) translates triggers, conditions, actions and modes into crabode.
- The appendices hold a [glossary](appendices/glossary.md), the [compiler errors](appendices/compiler-errors.md) you will meet, the [Cargo features](appendices/cargo-features.md), the [environment variables](appendices/environment-variables.md), the [supported versions](appendices/supported-versions.md) and [further reading](appendices/further-reading.md).

Every piece of Rust in this book is code that is compiled and run by crabode's own tests, so what you read is what works. Every name from the API is a link to its documentation on docs.rs, at its first mention on a page.

All the examples are set in one fictional house: a hall, a porch, a kitchen, a living room, a bedroom and a garage, with two people and a few sensors. It is described by the generated code, in [Generating your home](getting-started/generating-your-home.md). Your home has its own entities; wherever the book writes `light::PORCH`, you write the constant that your own code has.

This book is for crabode 0.2, Rust 1.96 or newer, and Home Assistant 2025.12 or newer. [Supported versions](appendices/supported-versions.md) has the details.

## Summary

- crabode is a Rust framework: automations are async functions, checked against your own home by the compiler and tested against a fake Home Assistant.
- YAML, AppDaemon and NetDaemon are all good tools; crabode is for people who want types and tests, and accept Rust and a build step for them.
- The book has two readers: Home Assistant users new to Rust, and Rust users new to Home Assistant.
- Read chapters 1 and 2 in order; use the rest as concepts and reference.
