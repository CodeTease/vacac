#include <stdint.h>
#include <stdlib.h>

/*
 * Small native shim for operations Vaca's standard library does not expose
 * directly:
 *   - converting a Unicode scalar value to its UTF-8 byte sequence
 *   - correctly rounded decimal-to-f64 conversion via libc strtod
 *
 * The returned UTF-8 pointer is borrowed. A ring of thread-local buffers keeps
 * it valid across several calls in one expression; Vaca copies the bytes
 * immediately when concatenating or slicing.
 */
const char *vaca_json_utf8(int64_t codepoint) {
    static _Thread_local char buffers[8][5];
    static _Thread_local unsigned next = 0;

    unsigned slot = next;
    next = (next + 1U) % 8U;
    char *out = buffers[slot];
    uint32_t cp = (uint32_t)codepoint;

    if (cp <= 0x7FU) {
        out[0] = (char)cp;
        out[1] = '\0';
    } else if (cp <= 0x7FFU) {
        out[0] = (char)(0xC0U | (cp >> 6));
        out[1] = (char)(0x80U | (cp & 0x3FU));
        out[2] = '\0';
    } else if (cp <= 0xFFFFU) {
        out[0] = (char)(0xE0U | (cp >> 12));
        out[1] = (char)(0x80U | ((cp >> 6) & 0x3FU));
        out[2] = (char)(0x80U | (cp & 0x3FU));
        out[3] = '\0';
    } else {
        out[0] = (char)(0xF0U | (cp >> 18));
        out[1] = (char)(0x80U | ((cp >> 12) & 0x3FU));
        out[2] = (char)(0x80U | ((cp >> 6) & 0x3FU));
        out[3] = (char)(0x80U | (cp & 0x3FU));
        out[4] = '\0';
    }
    return out;
}

double vaca_json_parse_f64(const char *text) {
    return strtod(text, NULL);
}
