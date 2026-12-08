#!/usr/bin/env bash
set -euo pipefail

project=$(cd -- "$(dirname -- "$0")/.." && pwd)
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
    printf 'Run these tests in the x86-64 Linux course environment.\n' >&2
    exit 2
fi

export LO_COMPILER=${LO_COMPILER:-"$project/../lo-runtime-lo5/compiler/target/release/lo-compiler"}
export LO_RUNTIME=${LO_RUNTIME:-"$project/../lo-runtime-lo5/rust/target/release/liblo_runtime.a"}
unset LO_CHESS_GUI_PORT LO_CHESS_STORE_SOURCE LO_CHESS_SAVE
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"

cat "$project/serial/Serial.lo" "$project"/engine/*.lo "$project"/engine/pieces/*.lo "$project/tests/Rules.lo" > "$scratch/rules.lo"
"$LO_COMPILER" --native "$scratch/rules.lo" "$scratch/rules" --runtime "$LO_RUNTIME"
"$scratch/rules"

cat "$project"/serial/*.lo "$project"/engine/*.lo "$project"/engine/pieces/*.lo "$project/tests/SerialRoundTrip.lo" > "$scratch/serial.lo"
"$LO_COMPILER" --native "$scratch/serial.lo" "$scratch/serial" --runtime "$LO_RUNTIME"
"$scratch/serial"

"$project/build-console.sh" "$scratch/chess-console"
boards=$(printf 'board\nquit\n' | "$scratch/chess-console")
[[ $(grep -Fxc '8 r n b q k b n r' <<< "$boards") == 2 ]]
[[ $(grep -Fxc '1 R N B Q K B N R' <<< "$boards") == 2 ]]
[[ $(grep -Fxc '  a b c d e f g h' <<< "$boards") == 2 ]]
mate=$(printf 'move f2 f3\nmove e7 e5\nmove g2 g4\nmove d8 h4\ninspect game\nquit\n' |
    "$scratch/chess-console")
grep -Fq 'result: String = Black wins by checkmate.' <<< "$mate"

retry=$(printf 'new\nmove z9 e2\nmove e2 z9\nmove e2 e4\ninspect e4\nquit\n' |
    "$scratch/chess-console")
[[ $(grep -Fxc 'Invalid square.' <<< "$retry") == 2 ]]
grep -Fxq 'Pawn' <<< "$retry"
grep -Fxq '4 . . . . P . . .' <<< "$retry"
grep -Fxq 'Black to move' <<< "$retry"
"$scratch/chess-console" < /dev/null > /dev/null
printf 'quit' | "$scratch/chess-console" > /dev/null
printf 'Native terminal tests passed.\n'

mkdir persistence
cd persistence
written=$(printf 'move e2 e4\nset e4 kind Queen\nset h1 castling false\nquit\n' |
    "$scratch/chess-console")
first=$(cat saves/.latest)
[[ $first =~ ^saves/chess-[0-9]{4}-[0-9]{2}-[0-9]{2}_[0-9]{2}-[0-9]{2}-[0-9]{2}Z\.json$ ]]
[[ $(grep -Fxc "Game state saved to $first" <<< "$written") == 3 ]]
[[ $(head -n 1 "$first") == '{' ]]
grep -Fxq '  "version": 2,' "$first"
grep -Fxq '  "root": 1,' "$first"
grep -Eq '^        "board": \{ "ref": [1-9][0-9]* \},$' "$first"
cp "$first" "$scratch/good.save"

restored=$(printf 'inspect e4\ninspect game\ninspect h1\nset e1 kind Queen\nquit\n' |
    "$scratch/chess-console")
grep -Fxq 'Saved game loaded.' <<< "$restored"
grep -Fxq '4 . . . . Q . . .' <<< "$restored"
grep -Fxq 'Queen' <<< "$restored"
grep -Fxq '  whiteTurn: bool = false' <<< "$restored"
grep -Fxq '  castling: bool = false' <<< "$restored"
cmp "$scratch/good.save" "$first"

written=$(printf 'new\nmove d2 d4\nquit\n' | "$scratch/chess-console")
second=$(cat saves/.latest)
[[ $second != "$first" ]]
[[ $(grep -Fxc "Game state saved to $second" <<< "$written") == 2 ]]
cmp "$scratch/good.save" "$first"
cp "$second" "$scratch/second.save"

restored=$(printf 'load %s\ninspect e4\nset h1 castling true\nquit\n' "${first##*/}" |
    "$scratch/chess-console")
grep -Fxq 'Queen' <<< "$restored"
grep -Fxq "Game state saved to $first" <<< "$restored"
[[ $(cat saves/.latest) == "$first" ]]
cmp "$scratch/second.save" "$second"

head -c 12 "$scratch/good.save" > saves/truncated.json
sed 's/"index": 28/"index": 88/g' "$scratch/good.save" > saves/invalid.json
invalid=$(printf 'load truncated.json\nload saves/invalid.json\nload ../invalid.json\ninspect e4\nquit\n' |
    "$scratch/chess-console" 2>"$scratch/load.err")
[[ $(grep -Fxc 'No saved game could be loaded.' <<< "$invalid") == 3 ]]
grep -Fxq 'Queen' <<< "$invalid"
grep -Fxq 'Invalid chess snapshot format.' "$scratch/load.err"
grep -Fxq 'Invalid chess position in snapshot.' "$scratch/load.err"
grep -Fxq 'Use a .json or .save filename inside saves/.' "$scratch/load.err"
[[ $(cat saves/.latest) == "$first" ]]
printf 'Named saves, automatic resume, and manual load tests passed.\n'

cd "$scratch"
mkdir cheats
cd cheats
cheats=$(printf 'set d8 color White\nset c8 color White\nset c8 kind Queen\nset c8 kind King\nset e1 kind Queen\nset e1 color Black\nset e1 position e3\nset c8 position e8\nset d1 position e7\nset a1 kind Pawn\nmove b1 b5\nset b1 position b5\ninspect e7\nquit\n' |
    "$scratch/chess-console")
[[ $(grep -Fxc 'That edit would put a king in check.' <<< "$cheats") == 2 ]]
grep -Fxq 'c8.color = White' <<< "$cheats"
grep -Fxq 'c8.kind = Queen' <<< "$cheats"
grep -Fxq 'An edit cannot create another king.' <<< "$cheats"
grep -Fxq "A king's kind cannot be edited." <<< "$cheats"
[[ $(grep -Fxc 'A king cannot be edited or relocated.' <<< "$cheats") == 2 ]]
grep -Fxq 'An edit cannot replace a king.' <<< "$cheats"
grep -Fxq 'a1.kind = Pawn' <<< "$cheats"
grep -Fxq 'Illegal move.' <<< "$cheats"
grep -Fxq 'b1.position = b5' <<< "$cheats"
[[ $(grep -Fc 'Game state saved to ' <<< "$cheats") == 4 ]]
grep -Fxq 'Pawn' <<< "$cheats"

restored=$(printf 'inspect game\ninspect a1\nquit\n' | "$scratch/chess-console")
grep -Fxq 'Saved game loaded.' <<< "$restored"
grep -Fxq '8 r n Q q k b n r' <<< "$restored"
grep -Fxq '5 . N . . . . . .' <<< "$restored"
grep -Fxq '1 P . B Q K B N R' <<< "$restored"
grep -Fxq '  whiteTurn: bool = true' <<< "$restored"
grep -Fxq '  white: bool = true' <<< "$restored"
printf 'Reflective cheat and save round-trip tests passed.\n'

cd "$scratch"
mkdir promotion
cd promotion
promoted=$(printf 'set a2 position a7\nmove a7 b8\ninvalid\ncancel\nmove a7 b8\n4\ninspect b8\nquit\n' | "$scratch/chess-console")
[[ $(grep -Fc 'Promote to 1 Queen' <<< "$promoted") == 3 ]]
grep -Fxq 'Promotion canceled.' <<< "$promoted"
grep -Fxq 'Knight' <<< "$promoted"
[[ $(grep -Fc 'Game state saved to ' <<< "$promoted") == 2 ]]
