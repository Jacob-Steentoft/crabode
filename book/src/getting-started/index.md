# Getting started

This chapter takes you from nothing to a program that talks to your Home Assistant. When you have read it you will be able to install the tools, generate the typed Rust code of your own home, and run a first program that reads states and changes nothing.

The chapter has four pages:

1. [Installation](installation.md): Rust, the `crabode-codegen` command, the dependencies of a project and a long-lived access token that stays out of the project.
2. [Generating your home](generating-your-home.md): the two commands that turn your Home Assistant's entities, areas and services into Rust, and what the generated code holds.
3. [Hello, house](hello-house.md): a first program that logs a few states and calls no service, so it is safe to run against the home you live in.
4. [The Rust and the Home Assistant you need](primers.md): two short primers. Read the one for the side you are new to, or both.

If you know Rust but not Home Assistant, or the other way round, read the last page first. It is short.

## What you need

- **Rust 1.96 or newer.** [Installation](installation.md) says how to get it.
- **A Home Assistant that you can reach from this machine,** release 2025.12 or newer. It can be on another machine; the program talks to it over the network.
- **A long-lived access token** for it. You make one in your profile in Home Assistant.
- **An MQTT broker,** but only if you later want entities that the program owns (the `mqtt` feature, in [Entities of your own](../mqtt.md)). You do not need one for anything in this chapter or in [the tutorial](../tutorial.md).

The tutorial that follows this chapter uses a porch with a light and a motion sensor. Those are entities of the book's fictional house, which has its own generated code. When you work against your own home, your generated code has your own entities, and you use those.

## Summary

- Chapter 1 installs the tools, generates the code of your home and runs a read-only program.
- You need Rust 1.96, a reachable Home Assistant 2025.12 or newer, and a long-lived access token.
- Nothing in this chapter changes anything in your house.
