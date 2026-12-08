#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "json_text.h"

enum { LINE_CAPACITY = 1024, FRAME_CAPACITY = 4096, SNAPSHOT_CAPACITY = 1024 * 1024 };

typedef struct {
    const void *descriptor;
    uint32_t gc_bits;
    uint32_t flags;
    uint32_t length;
    unsigned char data[];
} LoString;

_Static_assert(sizeof(void *) == 8, "the console bridge targets the native LO ABI");
extern void *lo_string_new(const unsigned char *, uint32_t);
extern void __real_lo_print_string(const LoString *, int32_t);

typedef struct {
    unsigned char data[LINE_CAPACITY];
    size_t length;
    bool overflow;
} InputLine;

static int listener = -1;
static int gui = -1;
static bool initialized;
static bool terminal = true;
static bool prompt_visible;
static InputLine terminal_line, gui_line;
static InputLine *pending;
static unsigned char latest[FRAME_CAPACITY];
static size_t latest_length;
static unsigned char *file_reply;
static size_t file_reply_length;
static bool file_reply_ready;
static unsigned char *records;
static size_t records_length, records_offset;
static size_t record_start, record_length;
static bool record_payload_pending;
static JsonToken json_payload;

static bool valid_utf8(const unsigned char *bytes, size_t length) {
    for (size_t i = 0; i < length;) {
        unsigned first = bytes[i++];
        if (first < 0x80) continue;
        unsigned extra, low = 0x80, high = 0xbf;
        if (first >= 0xc2 && first <= 0xdf) {
            extra = 1;
        } else if (first >= 0xe0 && first <= 0xef) {
            extra = 2;
            if (first == 0xe0) low = 0xa0;
            if (first == 0xed) high = 0x9f;
        } else if (first >= 0xf0 && first <= 0xf4) {
            extra = 3;
            if (first == 0xf0) low = 0x90;
            if (first == 0xf4) high = 0x8f;
        } else {
            return false;
        }
        if (extra > length - i || bytes[i] < low || bytes[i] > high) return false;
        ++i;
        for (unsigned j = 1; j < extra; ++j) {
            if (bytes[i] < 0x80 || bytes[i] > 0xbf) return false;
            ++i;
        }
    }
    return true;
}

static void reply_bytes(const unsigned char *data, size_t length) {
    file_reply_ready = true;
    file_reply_length = 0;
    file_reply = malloc(length);
    if (file_reply != NULL && length > 0) {
        memcpy(file_reply, data, length);
        file_reply_length = length;
    }
}

static void reply_text(const char *text) {
    reply_bytes((const unsigned char *)text, strlen(text));
}


enum { SAVE_PATH_CAPACITY = 256 };
static const char save_directory[] = "saves/";
static const char recent_path[] = "saves/.latest";
static const char legacy_save[] = "saves/chess.save";
static char active_save[SAVE_PATH_CAPACITY];
static char pending_save[SAVE_PATH_CAPACITY];

static const char *configured_path(void) {
    const char *path = getenv("LO_CHESS_SAVE");
    return (path != NULL && *path != '\0') ? path : NULL;
}

static bool store_available(void) {
    if (mkdir("saves", 0755) == 0 || errno == EEXIST) return true;
    perror("Chess save directory");
    return false;
}

// Reject paths outside saves/ and hidden metadata files.
static bool named_save(char path[SAVE_PATH_CAPACITY], const unsigned char *name, size_t length) {
    size_t prefix = sizeof save_directory - 1;
    if (length >= prefix && memcmp(name, save_directory, prefix) == 0) {
        name += prefix;
        length -= prefix;
    }
    if (length < 6 || length >= SAVE_PATH_CAPACITY - prefix || name[0] == '.' ||
        (memcmp(name + length - 5, ".json", 5) != 0 &&
         memcmp(name + length - 5, ".save", 5) != 0)) return false;
    for (size_t i = 0; i < length; ++i) {
        unsigned char c = name[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') ||
              (c >= 'A' && c <= 'Z') || c == '.' || c == '-' || c == '_')) return false;
    }
    memcpy(path, save_directory, prefix);
    memcpy(path + prefix, name, length);
    path[prefix + length] = '\0';
    return true;
}

static void find_recent(void) {
    FILE *file = fopen(recent_path, "rb");
    if (file == NULL) {
        if (errno == ENOENT) memcpy(pending_save, legacy_save, sizeof legacy_save);
        else perror("Chess recent save");
        return;
    }
    unsigned char line[SAVE_PATH_CAPACITY];
    size_t length = fread(line, 1, sizeof line, file);
    bool complete = !ferror(file) && feof(file);
    fclose(file);
    if (complete && length > 0 && line[length - 1] == '\n') --length;
    if (!complete || !named_save(pending_save, line, length)) {
        fputs("Invalid recent chess save location.\n", stderr);
    }
}

static int atomic_write(const char *path, const unsigned char *data, size_t length,
                        bool exclusive) {
    static const char suffix[] = ".tmp.XXXXXX";
    char *temporary = malloc(strlen(path) + sizeof suffix);
    if (temporary == NULL) return ENOMEM;
    strcpy(temporary, path);
    strcat(temporary, suffix);
    int fd = mkstemp(temporary);
    if (fd < 0) {
        int problem = errno;
        free(temporary);
        return problem;
    }
    int problem = 0;
    size_t offset = 0;
    while (offset < length) {
        ssize_t count = write(fd, data + offset, length - offset);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) {
            problem = count < 0 ? errno : EIO;
            break;
        }
        offset += (size_t)count;
    }
    if (problem == 0 && fsync(fd) != 0) problem = errno;
    if (close(fd) != 0 && problem == 0) problem = errno;
    if (problem == 0) {
        int result = exclusive ? link(temporary, path) : rename(temporary, path);
        if (result != 0) problem = errno;
    }
    if (exclusive || problem != 0) unlink(temporary);
    free(temporary);
    return problem;
}

static void remember_save(const char *path) {
    char line[SAVE_PATH_CAPACITY + 1];
    int length = snprintf(line, sizeof line, "%s\n", path);
    int problem = atomic_write(recent_path, (const unsigned char *)line, (size_t)length, false);
    if (problem != 0) fprintf(stderr, "Could not update %s: %s\n", recent_path, strerror(problem));
}

static int save_new_game(const unsigned char *data, size_t length) {
    time_t now = time(NULL);
    struct tm utc;
    char timestamp[32];
    if (now == (time_t)-1 || gmtime_r(&now, &utc) == NULL ||
        strftime(timestamp, sizeof timestamp, "%Y-%m-%d_%H-%M-%SZ", &utc) == 0) return EIO;
    for (unsigned n = 1; n <= 10000; ++n) {
        char path[SAVE_PATH_CAPACITY];
        if (n == 1) snprintf(path, sizeof path, "%schess-%s.json", save_directory, timestamp);
        else snprintf(path, sizeof path, "%schess-%s-%u.json", save_directory, timestamp, n);
        int problem = atomic_write(path, data, length, true);
        if (problem == 0) {
            strcpy(active_save, path);
            return 0;
        }
        if (problem != EEXIST) return problem;
    }
    return EEXIST;
}

static void save_snapshot(const unsigned char *data, size_t length) {
    const char *fixed = configured_path();
    file_reply_ready = true;
    if (length == 0 || length > SNAPSHOT_CAPACITY) {
        fputs("Invalid snapshot length.\n", stderr);
        return;
    }
    int problem;
    if (fixed != NULL) {
        problem = atomic_write(fixed, data, length, false);
    } else {
        if (!store_available()) return;
        if (active_save[0] == '\0' || strcmp(active_save, legacy_save) == 0) {
            problem = save_new_game(data, length);
        } else {
            problem = atomic_write(active_save, data, length, false);
        }
    }
    if (problem != 0) {
        fprintf(stderr, "Could not save chess snapshot: %s\n", strerror(problem));
        return;
    }
    if (fixed == NULL) remember_save(active_save);
    reply_text(fixed != NULL ? fixed : active_save);
}

static void load_snapshot(const unsigned char *name, size_t length) {
    file_reply_ready = true;
    pending_save[0] = '\0';
    const char *path = configured_path();
    if (path != NULL && length != 0) {
        fputs("Named saves are unavailable with LO_CHESS_SAVE set.\n", stderr);
        return;
    }
    if (path == NULL) {
        if (length == 0) find_recent();
        else if (!named_save(pending_save, name, length)) {
            fputs("Use a .json or .save filename inside saves/.\n", stderr);
            return;
        }
        if (pending_save[0] == '\0') return;
        path = pending_save;
    }
    FILE *file = fopen(path, "rb");
    if (file == NULL) {
        if (errno != ENOENT) perror("Chess snapshot");
        return;
    }
    file_reply = malloc(SNAPSHOT_CAPACITY + 1);
    if (file_reply != NULL) {
        file_reply_length = fread(file_reply, 1, SNAPSHOT_CAPACITY + 1, file);
        if (ferror(file) || file_reply_length > SNAPSHOT_CAPACITY ||
            !valid_utf8(file_reply, file_reply_length)) {
            fputs("Could not read the chess snapshot.\n", stderr);
            file_reply_length = 0;
        }
    }
    fclose(file);
}

// Only accept the path after LO has decoded and validated the position.
static void accept_loaded_save(void) {
    if (pending_save[0] == '\0') return;
    strcpy(active_save, pending_save);
    pending_save[0] = '\0';
    remember_save(active_save);
}



// This is a text-record codec only. LO decides what records mean.
static void close_records(void) {
    free(json_payload.payload);
    json_payload = (JsonToken){0};
    free(records);
    records = NULL;
    records_length = records_offset = 0;
    record_payload_pending = false;
}

static void open_records(const unsigned char *data, size_t length) {
    close_records();
    if (length == 0 || length > SNAPSHOT_CAPACITY) return;
    records = malloc(length);
    if (records == NULL) return;
    memcpy(records, data, length);
    records_length = length;
}

static void next_record(void) {
    if (records == NULL) {
        reply_text("invalid");
        return;
    }
    if (records_offset == records_length) {
        reply_text("end");
        return;
    }
    size_t at = records_offset;
    size_t start = at;
    size_t length = 0;
    while (at < records_length && records[at] >= '0' && records[at] <= '9') {
        length = length * 10 + (size_t)(records[at++] - '0');
        if (length > SNAPSHOT_CAPACITY || at - start > 7) {
            reply_text("invalid");
            return;
        }
    }
    if (at == start || at == records_length || records[at++] != ':' ||
        length >= records_length - at || records[at + length] != '\n') {
        reply_text("invalid");
        return;
    }
    record_start = at;
    record_length = length;
    records_offset = at + length + 1;
    record_payload_pending = true;
    reply_text("ok");
}

static void next_json_token(void) {
    json_payload = json_next(records, records_length, &records_offset);
    reply_text(json_payload.kind);
}

static void draw_prompt(const unsigned char *text, size_t length) {
    if (!prompt_visible && terminal && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)) {
        fwrite(text, 1, length, stdout);
        fflush(stdout);
        prompt_visible = true;
    }
}

static void end_prompt(void) {
    if (prompt_visible) {
        fputc('\n', stdout);
        fflush(stdout);
        prompt_visible = false;
    }
}

static void drop_gui(void) {
    if (gui >= 0) close(gui);
    gui = -1;
    gui_line = (InputLine){0};
}

static void send_frame(void) {
    size_t offset = 0;
    while (gui >= 0 && offset < latest_length) {
        ssize_t count = send(gui, latest + offset, latest_length - offset, MSG_NOSIGNAL);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) {
            drop_gui();
            return;
        }
        offset += (size_t)count;
    }
}

static void open_listener(void) {
    const char *port = getenv("LO_CHESS_GUI_PORT");
    if (port == NULL || *port == '\0') return;
    char *end;
    long value = strtol(port, &end, 10);
    if (*end != '\0' || value < 1 || value > 65535) {
        fputs("Invalid LO_CHESS_GUI_PORT. Running terminal only.\n", stderr);
        return;
    }
    listener = socket(AF_INET, SOCK_STREAM, 0);
    if (listener < 0) {
        perror("Chess GUI socket");
        return;
    }
    int reuse = 1;
    setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof reuse);
    struct sockaddr_in address = {0};
    address.sin_family = AF_INET;
    address.sin_port = htons((uint16_t)value);
    address.sin_addr.s_addr = htonl(getenv("LO_CHESS_GUI_BIND_ALL") ? INADDR_ANY : INADDR_LOOPBACK);
    if (bind(listener, (struct sockaddr *)&address, sizeof address) < 0 ||
        listen(listener, 1) < 0) {
        perror("Chess GUI listener");
        close(listener);
        listener = -1;
    }
}

static void accept_gui(void) {
    int connection = accept(listener, NULL, NULL);
    if (connection < 0) return;
    if (gui >= 0 || fcntl(connection, F_SETFL, O_NONBLOCK) < 0) {
        close(connection);
        return;
    }
    gui = connection;
    send_frame();
}

// Read exactly one available byte so lines from both sources can make progress.
static bool read_byte(int fd, InputLine *line, bool *closed) {
    unsigned char byte;
    ssize_t count = read(fd, &byte, 1);
    if (count < 0 && (errno == EINTR || errno == EAGAIN)) return false;
    if (count <= 0) {
        *closed = true;
        return line->length > 0 || line->overflow;
    }
    if (byte == '\n') return true;
    if (line->length == sizeof line->data) {
        line->overflow = true;
    } else {
        line->data[line->length++] = byte < 128 ? byte : 127;
    }
    return false;
}

static void *literal(const char *text) {
    return lo_string_new((const unsigned char *)text, (uint32_t)strlen(text));
}

void *__wrap_lo_read_string(void) {
    if (file_reply_ready) {
        void *reply = lo_string_new(file_reply, (uint32_t)file_reply_length);
        free(file_reply);
        file_reply = NULL;
        file_reply_length = 0;
        file_reply_ready = false;
        return reply;
    }
    if (json_payload.payload != NULL) {
        void *value = lo_string_new(json_payload.payload, (uint32_t)json_payload.length);
        free(json_payload.payload);
        json_payload = (JsonToken){0};
        return value;
    }
    if (record_payload_pending) {
        record_payload_pending = false;
        return lo_string_new(records + record_start, (uint32_t)record_length);
    }
    if (pending != NULL) {
        InputLine *line = pending;
        pending = NULL;
        if (line->overflow) {
            *line = (InputLine){0};
            unsigned char rejected[257];
            memset(rejected, '.', sizeof rejected);
            return lo_string_new(rejected, sizeof rejected);
        }
        void *text = lo_string_new(line->data, (uint32_t)line->length);
        *line = (InputLine){0};
        return text;
    }

    if (!initialized) {
        initialized = true;
        open_listener();
    }

    while (terminal || gui >= 0) {
        struct pollfd sources[] = {
            {terminal ? STDIN_FILENO : -1, POLLIN, 0},
            {gui, POLLIN, 0},
            {listener, POLLIN, 0},
        };
        if (poll(sources, 3, -1) < 0) {
            if (errno == EINTR) continue;
            perror("Chess console poll");
            break;
        }
        // Give a newly connected GUI its initial frame.
        if (sources[2].revents & POLLIN) accept_gui();
        if (sources[1].revents && sources[1].fd == gui) {
            bool closed = false;
            bool complete = read_byte(gui, &gui_line, &closed);
            if (closed) {
                drop_gui();
            } else if (complete) {
                pending = &gui_line;
                return literal("gui");
            }
        }
        if (sources[0].revents) {
            bool closed = false;
            bool complete = read_byte(STDIN_FILENO, &terminal_line, &closed);
            if (closed) {
                terminal = false;
                end_prompt();
            }
            if (complete) {
                // The terminal echoed the command and its newline.
                prompt_visible = false;
                pending = &terminal_line;
                return literal("terminal");
            }
        }
    }
    end_prompt();
    return literal("closed");
}

void __wrap_lo_print_string(const LoString *text, int32_t to_stderr) {
    if (to_stderr == 0 && text != NULL && text->length > 0) {
        size_t length = (size_t)text->length - 1;
        if (text->data[0] == 0x1f) {
            draw_prompt(text->data + 1, length);
            return;
        }
        if (text->data[0] == 0x1e) {
            if (length > sizeof latest) return;
            memcpy(latest, text->data + 1, length);
            latest_length = length;
            send_frame();
            return;
        }
        if (text->data[0] == 0x1d) {
            save_snapshot(text->data + 1, length);
            return;
        }
        if (text->data[0] == 0x1b && length > 0) {
            switch (text->data[1]) {
                case 'Q':
                    file_reply_ready = true;
                    file_reply_length = 0;
                    if (length - 1 <= SNAPSHOT_CAPACITY) {
                        file_reply = json_quote(text->data + 2, length - 1, &file_reply_length);
                    }
                    return;
                case 'J': next_json_token(); return;
                case 'B': open_records(text->data + 2, length - 1); return;
                case 'N': next_record(); return;
                case 'C': close_records(); return;
            }
        }
        if (text->data[0] == 0x1c) {
            load_snapshot(text->data + 1, length);
            return;
        }
        if (text->data[0] == 0x19 && length == 0) {
            active_save[0] = '\0';
            pending_save[0] = '\0';
            return;
        }
        if (text->data[0] == 0x18 && length == 0) {
            accept_loaded_save();
            return;
        }
    }
    if (to_stderr == 0 && text != NULL && text->length > 0) end_prompt();
    __real_lo_print_string(text, to_stderr);
}
