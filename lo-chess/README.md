# LiveOak chess

Two players share a terminal. White moves first. The game implements check,
checkmate, stalemate, castling, en passant, and promotion. Repetition,
move-count draws, and dead-position adjudication are outside this version.

## Play

The native console owns the terminal and accepts optional Tk events on a
separate connection. The same LO game handles typed commands and GUI moves.

From the chess project root, start the console in the first terminal.

```sh
./run-console.sh
```

After the welcome line appears, start the GUI in a second terminal.

```sh
./run-console-gui.sh
```

The first script runs the built executable in Docker on macOS. The second
runs Tk locally using Python with Tk (Homebrew Python 3.12 on the class Mac).
They default to port `48765`. To change the port, set
`LO_CHESS_GUI_PORT` to the same value in both terminals. Use
`LO_CHESS_PYTHON` to select another Python installation with Tk.

Type `help` for commands or `board` to reprint the current position. Use
`move e2 e4` in the console or click a source and destination in the GUI. A short reflection demo is `move e2 e4`,
`inspect e4`, `set e4 kind Queen`, and `inspect e4`. Use `inspect e1` to see king eligibility and
`set e1 castling true` or `set h1 castling true` to edit it. Castling
requires both pieces to be eligible and normal castling legality still applies.

### Reflective piece edits

- `set <square> kind <Pawn|Knight|Bishop|Rook|Queen>` changes a piece's kind.
  Pawns can be placed on the first or eighth rank.
- `set <square> color <White|Black>` changes a piece's side.
- `set <square> position <destination>` relocates a piece regardless of its
  movement rules or whose turn it is. It can replace a non-king occupant.

Edits leave the turn unchanged. They cannot change, relocate, replace, or
create a king, or put either king newly in check. On the starting board,
`set d8 color White` is rejected because the queen would attack Black's king.
`set c8 color White` works because the bishop does not create check.
You can then use `set c8 kind Queen`. Accepted edits are saved and shown in both interfaces. Ordinary `move`
commands use the chess rules.

## Build

Build in the x86-64 Linux course environment with a built LO-5 compiler and
Rust runtime archive. Override `LO_COMPILER` and `LO_RUNTIME` if necessary.

```sh
./build-console.sh ./chess-console
./chess-console
```

From macOS, rebuild with the local course image and the sibling LO-5
checkout. This writes `chess-console` to the chess project root.

```sh
docker run --pull=never --rm --platform linux/amd64 \
  -v "$PWD:/chess" -v "$PWD/../lo-runtime-lo5:/lo5:ro" \
  cs378h-native:latest bash -lc '
    set -e
    cargo build --offline --release --manifest-path /lo5/compiler/Cargo.toml --target-dir /tmp/lo-compiler
    cargo build --offline --release --manifest-path /lo5/rust/Cargo.toml --target-dir /tmp/lo-runtime
    LO_COMPILER=/tmp/lo-compiler/release/lo-compiler LO_RUNTIME=/tmp/lo-runtime/release/liblo_runtime.a \
      /chess/build-console.sh /chess/chess-console'
```

## Command, GUI, and persistence adapters

- `console/CommandLine.lo` tokenizes input. `console/ChessCommand.lo` checks its
  chess command syntax.
- `console/ChessConsole.lo` dispatches commands and owns selection, promotion,
  and board frames. `console/Inspector.lo` performs checked reflection.
- `native/console_bridge.c` waits for direct stdin or a GUI event and handles
  snapshot file I/O. Only the native console executable links this bridge.

## Save and load

Each `new` starts a separate game and writes a checkpoint under
[`saves/`](saves/), for example `saves/chess-2026-12-06_21-30-15Z.json`.
Names use UTC, with a numeric suffix when two games are created in the same
second. Accepted moves and reflective edits update the current game's file
atomically. The console prints its location after a successful save.

The console records the last saved or loaded path in `saves/.latest` and
resumes that game on startup. Type `load` to reload the last checkpoint or
`load <save-file>` to switch to a different JSON save in the directory.
The filename and the full relative `saves/...` path both work. An unreadable or
invalid snapshot leaves the current position intact. This build uses the version 2 save schema.

`ChessGameStore` captures and restores the `Game` graph through the reusable
serializer. The save is pretty-printed JSON with a version, root object ID,
and an object table. Each object has an ID, a class name, and a `fields`
object. References use `{ "ref": 7 }` and absent references use `null`.
The loader uses reflection to validate field names and types. Set
`LO_CHESS_SAVE` in the native process to use a single fixed file for testing.

With Python available in the Linux environment, exercise the reflection and
both input channels without opening a window.

```sh
python3 tests/console_native.py ./chess-console
```

## Engine class structure

The build assembles the classes in `engine/`, `engine/pieces/`, and `console/`
into a single source file using the sibling `lo-runtime-lo5` compiler.
`console/Main.lo` runs the terminal and GUI event loop.

| Class | Role |
| --- | --- |
| [Game](engine/Game.lo) | Owns the board, turn, castling rights, en passant target, result, and history. Start at `Game.play` to follow move validation and commit. |
| [Board](engine/Board.lo) | Holds eight rank lists and looks up squares. Indices run from `a1 = 0` through `h8 = 63`. |
| [Square](engine/Square.lo) | Holds its index, optional piece, and next square in the rank. |
| [Piece](engine/pieces/Piece.lo) | Holds color and kind. |
| [Candidate](engine/Candidate.lo) | Applies and reverses proposed moves for king-safety checks. |
| [MoveRecord](engine/MoveRecord.lo) | Captures committed coordinates and piece kinds by value and links to the previous move. |

## Serial library

The reusable LO classes live in [`serial/`](serial). `Serial` is an empty
base class for objects that belong in a snapshot. `Game`, `Board`, `Square`,
`Piece`, and `MoveRecord` extend it. `Candidate` is only used during move
validation.

Create a `SerialTypes` catalog and register one trusted instance of each
participating class, in parent-first order. Pass that catalog to
`new Serializer(types)`. `capture(root)` records field names and types from
`ReflectInfo` and reads their values with typed `getfield` calls. References
use object IDs, with ID zero reserved for null.

`restore(snapshot)` allocates all objects by class name first. It then checks
the records against class metadata and uses `setfield` to restore their values
and links. Both operations return null on a validation failure, with a
message available through `Serializer.error()`. The native round-trip fixture
in [`tests/SerialRoundTrip.lo`](tests/SerialRoundTrip.lo) shows both a generic
cyclic graph and a chess game.

## Tests

In the x86-64 Linux course environment, run `./tests/run.sh` with the same
`LO_COMPILER` and `LO_RUNTIME` options as the native build. It compiles the
rule fixtures and runs the terminal, save, and restart tests with the native backend.
