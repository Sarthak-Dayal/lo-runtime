"""Tk renderer for the native LO console. Run beside the terminal executable."""

from dataclasses import dataclass
from queue import Empty, Queue
import argparse
import socket
from threading import Thread
from time import monotonic, sleep
import tkinter as tk
from tkinter import ttk

PROMOTIONS = ("Queen", "Rook", "Bishop", "Knight")
GLYPHS = dict(zip("kqrbnp", "♚♛♜♝♞♟"))
PIECES = frozenset(".kqrbnpKQRBNP")


def square_name(index):
    return f"{'abcdefgh'[index % 8]}{index // 8 + 1}"


def index(name):
    if name == "-":
        return None
    if len(name) != 2 or name[0] not in "abcdefgh" or name[1] not in "12345678":
        raise ValueError("Invalid square from the LO console.")
    return (int(name[1]) - 1) * 8 + "abcdefgh".index(name[0])


@dataclass(frozen=True)
class Frame:
    revision: str
    board: str
    status: str
    message: str
    selected: int | None
    last: tuple
    promotion: bool
    description: str

    @classmethod
    def read(cls, stream):
        def line():
            value = stream.readline()
            if not value:
                raise EOFError("The LO console closed.")
            return value.removesuffix("\n")

        if line() != "STATE":
            raise ValueError("Invalid frame from the LO console.")
        revision, board, status, message, selected, start, end, promotion, description = (
            line() for _ in range(9)
        )
        if not revision.isascii() or not revision.isdecimal():
            raise ValueError("Invalid board revision from the LO console.")
        if len(board) != 64 or not set(board) <= PIECES or promotion not in ("true", "false"):
            raise ValueError("Invalid board frame from the LO console.")
        return cls(revision, board, status, message, index(selected),
                   (index(start), index(end)), promotion == "true", description)


class BoardView:
    def __init__(self, canvas):
        self.canvas = canvas

    def geometry(self):
        width, height = self.canvas.winfo_width(), self.canvas.winfo_height()
        cell = max(1, (min(width, height) - 38) // 8)
        return (width - cell * 8) // 2, (height - cell * 8) // 2, cell

    def draw(self, board="", selected=None, last=()):
        canvas = self.canvas
        canvas.delete("all")
        left, top, cell = self.geometry()
        right, bottom = left + 8 * cell, top + 8 * cell
        canvas.create_rectangle(left - 1, top - 1, right + 1, bottom + 1,
                                fill="#253d37", width=0)
        font = ("Arial", max(12, int(cell * .64)))
        for row in range(8):
            rank = 7 - row
            y = top + row * cell
            canvas.create_text(left - 10, y + cell / 2, text=str(rank + 1), fill="#495b51")
            for file in range(8):
                index = rank * 8 + file
                x = left + file * cell
                dark = (row + file) % 2
                color = ("#f0e6ce", "#769287")[dark]
                if index in last:
                    color = ("#dfdb94", "#a4ad62")[dark]
                if index == selected:
                    color = "#70acc5"
                canvas.create_rectangle(x, y, x + cell, y + cell, fill=color, width=0)
                if board and board[index] != ".":
                    piece = board[index]
                    glyph = GLYPHS[piece.lower()]
                    cx, cy = x + cell / 2, y + cell / 2
                    if piece.isupper():
                        for dx, dy in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                            canvas.create_text(cx + dx, cy + dy, text=glyph,
                                               font=font, fill="#33423b")
                    canvas.create_text(cx, cy, text=glyph, font=font,
                                       fill="#fffaeb" if piece.isupper() else "#20332d")
        for file, name in enumerate("abcdefgh"):
            canvas.create_text(left + (file + .5) * cell, bottom + 10, text=name,
                               fill="#495b51")


class Window:
    def __init__(self, root, connection, stream, initial):
        self.root = root
        self.connection = connection
        self.frame = None
        self.frames = Queue()
        self.connected = True
        root.title("LiveOak Chess")
        root.geometry("840x630")
        root.minsize(620, 415)
        root.configure(background="#f5f2ea")
        root.columnconfigure(0, weight=1)
        root.rowconfigure(0, weight=1)

        self.canvas = tk.Canvas(root, background="#f5f2ea", highlightthickness=0)
        self.canvas.grid(row=0, column=0, padx=(18, 4), pady=22, sticky="nsew")
        self.board_view = BoardView(self.canvas)
        self.canvas.bind("<Configure>", lambda _: self.draw())
        self.canvas.bind("<Button-1>", self.click)

        panel = ttk.Frame(root, padding=(16, 10, 14, 0))
        panel.grid(row=0, column=1, padx=(4, 12), pady=22, sticky="ns")
        self.status = ttk.Label(panel, text="Connecting to LiveOak…",
                                font=("TkDefaultFont", 18, "bold"), wraplength=172)
        self.status.pack(anchor="w")
        self.message = ttk.Label(panel, wraplength=172)
        self.message.pack(anchor="w", pady=(8, 0))
        self.history = ttk.Label(panel, wraplength=172)
        self.history.pack(anchor="w", pady=(24, 0))
        self.promotion = ttk.Frame(panel)
        for offset, kind in enumerate(PROMOTIONS):
            button = ttk.Button(self.promotion, text=kind, width=7,
                                command=lambda piece=kind: self.send(f"promote {piece}"))
            button.grid(row=offset // 2, column=offset % 2, sticky="ew")
        ttk.Button(self.promotion, text="Cancel", command=lambda: self.send("cancel")).grid(
            row=2, column=0, columnspan=2, sticky="ew")
        self.new = ttk.Button(panel, text="New game", command=lambda: self.send("new"))
        self.new.pack(side="bottom", fill="x")
        self.new.state(["disabled"])
        self.frames.put(initial)
        Thread(target=self.read_frames, args=(stream,), daemon=True).start()
        root.after(20, self.poll)

    def read_frames(self, stream):
        try:
            with stream:
                while True:
                    self.frames.put(Frame.read(stream))
        except (OSError, ValueError, EOFError) as error:
            self.frames.put(str(error))

    def poll(self):
        while True:
            try:
                event = self.frames.get_nowait()
            except Empty:
                break
            if isinstance(event, str):
                self.connected = False
                self.status.configure(text="Disconnected")
                self.message.configure(text=event)
                self.promotion.pack_forget()
                self.new.state(["disabled"])
                return
            self.frame = event
            self.status.configure(text=event.status)
            self.message.configure(text=event.message)
            self.history.configure(text=event.description)
            self.new.state(["!disabled"])
            if event.promotion:
                self.promotion.pack(anchor="w", before=self.history, pady=(8, 0))
            else:
                self.promotion.pack_forget()
            self.draw()
        self.root.after(20, self.poll)

    def draw(self):
        if self.frame:
            self.board_view.draw(self.frame.board, self.frame.selected, self.frame.last)
        else:
            self.board_view.draw()

    def click(self, event):
        left, top, size = self.board_view.geometry()
        file = (event.x - left) // size
        row = (event.y - top) // size
        if 0 <= file < 8 and 0 <= row < 8:
            self.send(f"click {square_name((7 - row) * 8 + file)}")

    def send(self, event):
        if self.connected and self.frame:
            try:
                self.connection.sendall(f"{self.frame.revision} {event}\n".encode("ascii"))
            except OSError as error:
                self.frames.put(str(error))


def connect(port):
    # A container's port forward can accept a connection before LO is listening.
    deadline = monotonic() + 5
    while True:
        connection = stream = None
        try:
            connection = socket.create_connection(("127.0.0.1", port), timeout=.5)
            stream = connection.makefile("r", encoding="utf-8")
            initial = Frame.read(stream)
            connection.settimeout(None)
            return connection, stream, initial
        except (EOFError, OSError) as error:
            if stream:
                stream.close()
            if connection:
                connection.close()
            if monotonic() >= deadline:
                raise OSError(str(error)) from error
            sleep(.05)
        except ValueError:
            if stream:
                stream.close()
            if connection:
                connection.close()
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=48765)
    args = parser.parse_args()
    try:
        connection, stream, initial = connect(args.port)
        with connection:
            root = tk.Tk()
            Window(root, connection, stream, initial)
            root.mainloop()
            try:
                connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
    except (OSError, ValueError) as error:
        parser.exit(1, f"Could not connect to the LO console: {error}\n")


if __name__ == "__main__":
    main()
