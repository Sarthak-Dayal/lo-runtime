#ifndef CHESS_JSON_TEXT_H
#define CHESS_JSON_TEXT_H

#include <stddef.h>

typedef struct {
    const char *kind;
    unsigned char *payload;
    size_t length;
} JsonToken;

unsigned char *json_quote(const unsigned char *text, size_t length, size_t *result_length);
JsonToken json_next(const unsigned char *text, size_t length, size_t *offset);

#endif
