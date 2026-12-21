# Hello, house

A first, safe contact with a real Home Assistant: a read-only program that logs a few states and calls
no service, how it is run, and what its log says.

```rust
{{#rustdoc_include ../../listings/examples/hello_house.rs:hello_house}}
```

Its test:

```rust
{{#rustdoc_include ../../listings/examples/hello_house.rs:hello_house_test}}
```

A field that the house's `light.turn_on` does not have does not compile:

```rust,compile_fail
{{#include ../../listings/compile_fail/brightness_percent.rs:brightness_percent}}
```
