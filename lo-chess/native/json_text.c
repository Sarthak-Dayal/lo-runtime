#include "json_text.h"

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

unsigned char *json_quote(const unsigned char *text, size_t length, size_t *result_length) {
    static const unsigned char hex[] = "0123456789abcdef";
    if (length > (SIZE_MAX - 2) / 6) return NULL;
    unsigned char *output = malloc(length * 6 + 2);
    if (output == NULL) return NULL;
    size_t at = 0;
    output[at++] = '"';
    for (size_t i = 0; i < length; ++i) {
        unsigned char c = text[i];
        switch (c) {
            case '"': case '\\':
                output[at++] = '\\';
                output[at++] = c;
                break;
            case '\n': case '\r': case '\t':
                output[at++] = '\\';
                output[at++] = c == '\n' ? 'n' : (c == '\r' ? 'r' : 't');
                break;
            default:
                if (c < 0x20) {
                    memcpy(output + at, "\\u00", 4);
                    at += 4;
                    output[at++] = hex[c >> 4];
                    output[at++] = hex[c & 15];
                } else {
                    output[at++] = c;
                }
        }
    }
    output[at++] = '"';
    *result_length = at;
    return output;
}

static int hex_digit(unsigned char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

static int read_hex(const unsigned char *text, size_t length, size_t *at) {
    if (length - *at < 4) return -1;
    int scalar = 0;
    for (int i = 0; i < 4; ++i) {
        int digit = hex_digit(text[(*at)++]);
        if (digit < 0) return -1;
        scalar = scalar * 16 + digit;
    }
    return scalar;
}

static size_t write_utf8(unsigned char *at, unsigned scalar) {
    if (scalar < 0x80) {
        at[0] = (unsigned char)scalar;
        return 1;
    }
    if (scalar < 0x800) {
        at[0] = (unsigned char)(0xc0 | (scalar >> 6));
        at[1] = (unsigned char)(0x80 | (scalar & 63));
        return 2;
    }
    if (scalar < 0x10000) {
        at[0] = (unsigned char)(0xe0 | (scalar >> 12));
        at[1] = (unsigned char)(0x80 | ((scalar >> 6) & 63));
        at[2] = (unsigned char)(0x80 | (scalar & 63));
        return 3;
    }
    at[0] = (unsigned char)(0xf0 | (scalar >> 18));
    at[1] = (unsigned char)(0x80 | ((scalar >> 12) & 63));
    at[2] = (unsigned char)(0x80 | ((scalar >> 6) & 63));
    at[3] = (unsigned char)(0x80 | (scalar & 63));
    return 4;
}

static JsonToken invalid(void) { return (JsonToken){"invalid", NULL, 0}; }

static JsonToken read_string(const unsigned char *text, size_t length, size_t *offset) {
    size_t at = *offset + 1;
    unsigned char *output = malloc(length - *offset);
    if (output == NULL) return invalid();
    size_t count = 0;
    while (at < length) {
        unsigned char c = text[at++];
        if (c == '"') {
            *offset = at;
            return (JsonToken){"string", output, count};
        }
        if (c < 0x20) break;
        if (c != '\\') {
            output[count++] = c;
            continue;
        }
        if (at == length) break;
        switch (text[at++]) {
            case '"': output[count++] = '"'; break;
            case '\\': output[count++] = '\\'; break;
            case '/': output[count++] = '/'; break;
            case 'b': output[count++] = '\b'; break;
            case 'f': output[count++] = '\f'; break;
            case 'n': output[count++] = '\n'; break;
            case 'r': output[count++] = '\r'; break;
            case 't': output[count++] = '\t'; break;
            case 'u': {
                int scalar = read_hex(text, length, &at);
                if (scalar >= 0xd800 && scalar <= 0xdbff) {
                    if (length - at < 2 || text[at] != '\\' || text[at + 1] != 'u') goto fail;
                    at += 2;
                    int tail = read_hex(text, length, &at);
                    if (tail < 0xdc00 || tail > 0xdfff) goto fail;
                    scalar = 0x10000 + (scalar - 0xd800) * 1024 + tail - 0xdc00;
                }
                if (scalar < 0 || (scalar >= 0xdc00 && scalar <= 0xdfff)) goto fail;
                count += write_utf8(output + count, (unsigned)scalar);
                break;
            }
            default: goto fail;
        }
    }
fail:
    free(output);
    return invalid();
}

static int digit(unsigned char c) { return c >= '0' && c <= '9'; }

static JsonToken read_number(const unsigned char *text, size_t length, size_t *offset) {
    size_t start = *offset, at = start;
    if (text[at] == '-') ++at;
    if (at == length || !digit(text[at])) return invalid();
    if (text[at] == '0') {
        ++at;
        if (at < length && digit(text[at])) return invalid();
    } else {
        while (at < length && digit(text[at])) ++at;
    }
    if (at < length && text[at] == '.') {
        ++at;
        if (at == length || !digit(text[at])) return invalid();
        while (at < length && digit(text[at])) ++at;
    }
    if (at < length && (text[at] == 'e' || text[at] == 'E')) {
        ++at;
        if (at < length && (text[at] == '+' || text[at] == '-')) ++at;
        if (at == length || !digit(text[at])) return invalid();
        while (at < length && digit(text[at])) ++at;
    }
    unsigned char *output = malloc(at - start);
    if (output == NULL) return invalid();
    memcpy(output, text + start, at - start);
    *offset = at;
    return (JsonToken){"number", output, at - start};
}

JsonToken json_next(const unsigned char *text, size_t length, size_t *offset) {
    if (text == NULL) return invalid();
    size_t at = *offset;
    while (at < length &&
           (text[at] == ' ' || text[at] == '\t' || text[at] == '\r' || text[at] == '\n')) ++at;
    *offset = at;
    if (at == length) return (JsonToken){"end", NULL, 0};
    if (text[at] == '"') return read_string(text, length, offset);
    if (text[at] == '-' || digit(text[at])) return read_number(text, length, offset);

    static const char *const literals[] = {"{", "}", "[", "]", ",", ":", "true", "false", "null"};
    for (size_t i = 0; i < sizeof literals / sizeof literals[0]; ++i) {
        size_t size = strlen(literals[i]);
        if (size <= length - at && memcmp(text + at, literals[i], size) == 0) {
            *offset = at + size;
            return (JsonToken){literals[i], NULL, 0};
        }
    }
    return invalid();
}
