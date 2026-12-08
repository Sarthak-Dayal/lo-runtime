"""Integration tests for a built x86-64 Linux console binary."""
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time


binary = Path(sys.argv[1]).resolve()
environment = os.environ.copy()
environment.pop("LO_CHESS_GUI_PORT", None)
environment.pop("LO_CHESS_SAVE", None)


def console(script):
    with TemporaryDirectory() as directory:
        return subprocess.run([binary], cwd=directory, env=environment, input=script,
                              text=True, capture_output=True, timeout=20, check=True).stdout


def test_reflection():
    transcript = console(
        "help\nmove e2 e4\ninspect e4\nset e4 kind Queen\ninspect e4\n"
        "set e1 kind Queen\nset h1 castling maybe\nset b1 castling false\n"
        "set h1 castling false\ninspect h1\nset h1 castling true\ninspect h1\nquit\n"
    )
    assert "inspect <square|game>" in transcript, transcript
    assert 'Pawn' in transcript, transcript
    assert 'Queen' in transcript, transcript
    assert "A king's kind cannot be edited." in transcript, transcript
    assert "Use true or false for castling." in transcript, transcript
    assert "Only kings and rooks have castling rights." in transcript, transcript
    assert "castling: bool = false" in transcript, transcript
    assert "castling: bool = true" in transcript, transcript


def test_castling():
    transcript = console(
        "move e2 e4\nmove e7 e5\nmove g1 f3\nmove b8 c6\nmove f1 e2\nmove g8 f6\n"
        "move h1 g1\nset g1 castling true\nmove a7 a6\nmove g1 h1\nmove a6 a5\n"
        "move e1 g1\nset h1 castling true\nmove e1 g1\ninspect g1\ninspect f1\nquit\n"
    )
    assert "The piece must be on its home square." in transcript, transcript
    assert "Illegal move.\n" in transcript, transcript
    assert 'King' in transcript, transcript
    assert 'Rook' in transcript, transcript


def test_shared_game():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    with TemporaryDirectory() as directory, subprocess.Popen(
        [binary], cwd=directory, env={**environment, "LO_CHESS_GUI_PORT": str(port)},
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as app:
        try:
            deadline = time.monotonic() + 8

            def frame(stream):
                lines = [stream.readline().rstrip("\n") for _ in range(10)]
                if not lines[0]:
                    raise EOFError("The console closed the connection.")
                assert lines[0] == "STATE", lines
                return lines

            while True:
                connection = frames = None
                try:
                    connection = socket.create_connection(("127.0.0.1", port), timeout=.5)
                    frames = connection.makefile("r", encoding="utf-8")
                    first = frame(frames)
                    connection.settimeout(3)
                    break
                except (EOFError, OSError):
                    if frames:
                        frames.close()
                    if connection:
                        connection.close()
                    if time.monotonic() >= deadline or app.poll() is not None:
                        raise
                    time.sleep(.03)
            with connection, frames:
                assert first[3] == "White to move"

                # No terminal input is sent until the GUI has played e2-e4.
                connection.sendall(b"0 click e2\n")
                assert frame(frames)[5] == "e2"
                connection.sendall(b"0 click e4\n")
                played = frame(frames)
                assert played[2][28] == "P" and played[3] == "Black to move", played

                app.stdin.write("set e4 kind Queen\n")
                app.stdin.flush()
                edited = frame(frames)
                assert edited[2][28] == "Q" and edited[3] == "Black to move", edited

                # A click queued against the preceding board revision is ignored.
                connection.sendall(b"1 click e7\n")
                assert frame(frames)[5] == "-"
                app.stdin.write("new\nset a2 position a7\nmove a7 b8\n")
                app.stdin.flush()
                frame(frames)
                frame(frames)
                pending = frame(frames)
                assert pending[8] == "true" and pending[2][48] == "P", pending
                connection.sendall(f"{pending[1]} promote Bishop\n".encode("ascii"))
                promoted = frame(frames)
                assert promoted[8] == "false" and promoted[2][57] == "B", promoted
            app.stdin.write("inspect b8\nquit\n")
            app.stdin.flush()
            transcript, _ = app.communicate(timeout=5)
            assert "> move e2 e4\nMove accepted." in transcript, transcript
            assert 'Bishop' in transcript, transcript
        finally:
            if app.poll() is None:
                app.kill()


test_reflection()
test_castling()
test_shared_game()
print("Native console, reflection, and shared GUI connection tests passed.")
