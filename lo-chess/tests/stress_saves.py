"""Run against an absolute native console path or a launcher that honors cwd."""
import copy
import json
from pathlib import Path
import random
import re
import subprocess
import sys
from tempfile import TemporaryDirectory


command = sys.argv[1:]
command[0] = str(Path(command[0]).resolve())


def invoke(work, commands):
    return subprocess.run(command, input="\n".join([*commands, "quit", ""]), cwd=work,
                          text=True, capture_output=True, check=True, timeout=180)


def current(work):
    return work / (work / "saves/.latest").read_text().strip()


def board(output):
    return re.findall(r"^[1-8](?: [rnbqkpRNBQKP.]){8}$", output, re.MULTILINE)[-8:]


def pieces(data):
    objects = {obj["id"]: obj for obj in data["objects"]}
    squares = {obj["fields"]["index"]: obj for obj in objects.values() if obj["class"] == "Square"}
    return objects, squares


with TemporaryDirectory() as directory:
    work = Path(directory)
    scripted = invoke(work, [
        "set d8 color White", "set c8 color White", "set c8 kind Queen",
        "set a1 kind Pawn", "set b1 position b5", "set d1 position e7",
        "set e1 position e3", "set b5 position e8", "set a1 kind King",
        "set h1 position h3", "set h3 castling true", "set h3 position h1",
        "move e2 e4",
    ]).stdout
    assert scripted.count("That edit would put a king in check.") == 2, scripted
    for message in ("c8.kind = Queen", "a1.kind = Pawn", "b1.position = b5",
                    "An edit cannot replace a king.", "An edit cannot create another king.",
                    "The piece must be on its home square.", "Move accepted."):
        assert message in scripted, message

    rng = random.Random(20261207)
    squares = [f"{file}{rank}" for rank in range(1, 9) for file in "abcdefgh"]
    edits = []
    for _ in range(160):
        square = rng.choice(squares)
        field, choices = rng.choice([
            ("position", squares), ("kind", ["Pawn", "Knight", "Bishop", "Rook", "Queen", "King"]),
            ("color", ["White", "Black"]), ("castling", ["true", "false"]),
        ])
        edits.append(f"set {square} {field} {rng.choice(choices)}")
    stress = invoke(work, edits + ["board"]).stdout
    applied = stress.count("Game state saved to ")
    assert 10 < applied < len(edits), applied
    path = current(work)
    checkpoint = path.read_bytes()
    parsed = json.loads(checkpoint)
    objects, cells = pieces(parsed)
    assert len(cells) == 64
    assert sum(obj["class"] == "King" for obj in objects.values()) == 2
    assert objects[parsed["root"]]["fields"]["history"] is not None
    restarted = invoke(work, ["board", "load", "board"]).stdout
    assert restarted.count("Saved game loaded.") == 2, restarted
    assert board(stress) == board(restarted)
    assert checkpoint == path.read_bytes()

    # A corrupt import must leave the active game and the resume pointer intact.
    malformed = copy.deepcopy(parsed)
    _, bad_cells = pieces(malformed)
    bad_cells[0]["fields"]["next"] = {"ref": bad_cells[0]["id"]}
    (work / "saves/cycle.json").write_text(json.dumps(malformed))
    malformed = copy.deepcopy(parsed)
    bad_objects, bad_cells = pieces(malformed)
    occupied = next(cell for cell in bad_cells.values() if cell["fields"]["occupant"])
    other = next(cell for cell in bad_cells.values() if cell is not occupied)
    other["fields"]["occupant"] = occupied["fields"]["occupant"]
    (work / "saves/aliased.json").write_text(json.dumps(malformed))
    malformed = copy.deepcopy(parsed)
    bad_objects, bad_cells = pieces(malformed)
    rook = next(obj for obj in bad_objects.values() if obj["class"] == "Rook")
    location = next(cell for cell in bad_cells.values()
                    if cell["fields"]["occupant"] == {"ref": rook["id"]})
    rook["fields"]["castling"] = True
    away = next(cell for idx, cell in bad_cells.items()
                if 16 <= idx < 48 and not cell["fields"]["occupant"])
    away["fields"]["occupant"], location["fields"]["occupant"] = (
        location["fields"]["occupant"], away["fields"]["occupant"])
    (work / "saves/castling.json").write_text(json.dumps(malformed))
    rejected = invoke(work, ["load cycle.json", "load aliased.json", "board"])
    assert rejected.stdout.count("No saved game could be loaded.") == 2, rejected.stdout
    assert board(rejected.stdout) == board(restarted)
    assert current(work) == path and checkpoint == path.read_bytes()
    manual = invoke(work, ["load castling.json", "board"])
    assert manual.stdout.count("Saved game loaded.") == 2, manual.stdout
    assert board(manual.stdout) != board(restarted)
    assert current(work) == work / "saves/castling.json"
    assert path.read_bytes() == checkpoint
    print(f"160 randomized edits: {applied} accepted and reloaded. Manual edit loaded; two broken graphs rejected.")
