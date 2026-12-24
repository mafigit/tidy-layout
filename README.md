# tidy-layout

A layout engine for diagrams of cards and connections, in Rust, compiled to WebAssembly.

It is an **unofficial Rust port of TALA**, the layout engine of [D2](https://github.com/d2lang/d2),
with a small API of its own on top. It is not affiliated with or endorsed by Terrastruct.

## What it does

- `arrange`: places for all cards, as TALA arranges a diagram (the best of its three seeds).
  With `shortPaths: true` the shortest routes win instead: TALA's drawings and five more
  without its layers and rows of alike cards, which group cards at the price of long lines. On
  random diagrams 23% shorter, for three times the work; never longer than TALA's pick.
  Either drawing is then finished card by card: each card makes the move of TALA's optimizer
  once more, to a cheaper free place near the cards it is connected to (by the length of its
  connections, less TALA's reward for symmetry), and the cards are pushed together again. The
  finished drawing is kept where its routes read better. On random trees TALA's pick became
  12% shorter.
- `draw` and `pick`: the same in parts, for who has several processors: `draw` makes one of the
  drawings `arrange` picks from, `pick` takes them all and answers what `arrange` would.
- `route`: connectors around the cards, at right angles, with places for their labels.
  Different from TALA in these things:
  - No two connectors lie on one line. TALA lets connections of one card share an end and the
    line from it; here each gets its own line, 16 apart (closer where a card is in the way),
    and its own end on the card's side.
  - The ends of the connectors on one side of a card split that side into equal parts, in the
    order they had, not bunched where TALA let them leave. A connector straight from card to
    card stays, and so does an end whose line would then run through a card, onto another line
    or under a label: the others share the room beside it.
  - A label that would lie under a line, on a card or on another label moves to the nearest
    place beside its own line that is clear of all of them. Where there is none, lines that
    run beside its line move aside to make room for it, if they can. Where they cannot (their
    ends have no room on their cards) the label stays.
- `snap`: the free place nearest to where a card is dropped.

For the same diagram and seed the port gives the drawing TALA gives: the tests replay answers
recorded from TALA's own code (`tests/fixtures/`, see [docs/reference.md](docs/reference.md)).
Not ported: containers, labels of cards, connections from a card to itself.

## Use

- Rust: the crate `tidy-layout` (`src/api.rs` holds the three calls). Compiled to WebAssembly it
  exports `alloc`, `dealloc` and the calls by name (`src/wasm.rs`, the feature `wasm-exports`, on by
  default); a crate that links it into a module of its own takes it with `default-features = false`.
- JavaScript: `js/index.ts` loads the `.wasm` file and offers the same three calls.

## Build and test

Needs Rust with the `wasm32-unknown-unknown` target (see `rust-toolchain.toml`).

- `bin/build` compiles the engine into `pkg/tidy_layout.wasm`.
- `bin/build test` runs the Rust tests first.
- `pnpm install && pnpm test` also tests the JavaScript wrapper (needs Node and pnpm).
- `cargo run --release --example detours <request.json> [short|as-is] [file.svg]` measures how an
  arranged diagram reads: the length of its routes, how far they go out of their way, their
  crossings, bends and straight lines, and draws it. `as-is` routes the cards where they are;
  `detours random <count> [short]` sums over random diagrams. `tests/fixtures/shop.json` is a
  landscape of 22 cards; `examples/data/shop-people-row.json` the same with its people in one
  row on top.

## Licence

[MPL-2.0](LICENSE), as TALA's source, of which this is a translation. `src/gorand.rs` and
`src/gosort.rs` are ports of parts of Go's standard library, under Go's BSD-style licence
([LICENSE-GO](LICENSE-GO)). [NOTICE.md](NOTICE.md) says where each part comes from.

## AI disclosure

This port was written with AI assistance: the Rust code, the tests, the tools and the documents
were written by Claude Code (Anthropic's Claude models), directed by the maintainer.

- How it was checked: not by reading every line, but by comparing it with TALA. Every ported
  stage replays answers recorded from TALA's Go code and must match them, on the recorded
  fixtures and on some 137,000 generated diagrams; deliberately broken versions of the code
  must fail those tests (`tools/breaks/`).
- What that does not show: behaviour on diagrams unlike the tested ones. Use it at your own
  risk; the licence gives no warranty.
- The code is a translation of MPL-2.0 source, published under the same licence.
