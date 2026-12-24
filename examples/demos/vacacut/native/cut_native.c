#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <fcntl.h>
#include <langinfo.h>
#include <locale.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/*
 * Small native support layer for the Vaca cut implementation.
 *
 * It deliberately contains no cutting logic.  It only provides what Vaca's
 * text-oriented standard library does not expose:
 *   - raw, locale-independent byte input (including NUL and invalid UTF-8)
 *   - buffered raw byte output with reliable write-error reporting
 *   - command-line arguments that may contain non-UTF-8 bytes
 *   - one-byte Vaca strings for arbitrary bytes (diagnostics/quoting)
 *   - locale initialization for coreutils-style quote marks
 */

static int g_utf8_locale = 0;

/* ------------------------------------------------------------------------- */
/* Locale and arbitrary-byte string helpers                                  */

static char g_byte_strings[256][2];
static int g_byte_strings_ready = 0;

static void ensure_byte_strings(void) {
    if (g_byte_strings_ready) {
        return;
    }
    for (int i = 0; i < 256; i++) {
        g_byte_strings[i][0] = (char)i;
        g_byte_strings[i][1] = '\0';
    }
    g_byte_strings_ready = 1;
}

int64_t cutx_init(void) {
    if (setlocale(LC_ALL, "") == NULL) {
        (void)setlocale(LC_ALL, "C");
    }
    const char *codeset = nl_langinfo(CODESET);
    g_utf8_locale = (MB_CUR_MAX > 1 && codeset != NULL &&
                     (strcmp(codeset, "UTF-8") == 0 ||
                      strcmp(codeset, "UTF8") == 0));
    ensure_byte_strings();
    return g_utf8_locale ? 1 : 0;
}

const char *cutx_byte_str(int64_t byte) {
    ensure_byte_strings();
    if (byte < 0 || byte > 255) {
        return "";
    }
    return g_byte_strings[byte];
}

/* coreutils' emit_ancillary_info omits the translation-bug line for en_*
   message locales; C and every other locale include it. */
int64_t cutx_translation_note(void) {
    const char *messages_locale = setlocale(LC_MESSAGES, NULL);
    return (messages_locale == NULL ||
            strncmp(messages_locale, "en_", 3) != 0) ? 1 : 0;
}

/* ------------------------------------------------------------------------- */
/* Command-line arguments (raw bytes, read from /proc/self/cmdline)          */

static char *g_args_data = NULL;
static char **g_args = NULL;
static int64_t g_args_count = 0;
static int g_args_loaded = 0;

static void load_args(void) {
    if (g_args_loaded) {
        return;
    }
    g_args_loaded = 1;

    int fd = open("/proc/self/cmdline", O_RDONLY);
    if (fd < 0) {
        return;
    }

    size_t capacity = 4096;
    size_t length = 0;
    char *data = (char *)malloc(capacity);
    if (data == NULL) {
        (void)close(fd);
        return;
    }

    for (;;) {
        if (length + 1 >= capacity) {
            size_t next_capacity = capacity * 2;
            if (next_capacity <= capacity) {
                free(data);
                (void)close(fd);
                return;
            }
            char *grown = (char *)realloc(data, next_capacity);
            if (grown == NULL) {
                free(data);
                (void)close(fd);
                return;
            }
            data = grown;
            capacity = next_capacity;
        }
        ssize_t got;
        do {
            got = read(fd, data + length, capacity - length - 1);
        } while (got < 0 && errno == EINTR);
        if (got < 0) {
            free(data);
            (void)close(fd);
            return;
        }
        if (got == 0) {
            break;
        }
        length += (size_t)got;
    }
    (void)close(fd);
    if (length == 0) {
        free(data);
        return;
    }

    /* Every argument in /proc/self/cmdline is normally NUL-terminated. */
    if (data[length - 1] != '\0') {
        if (length + 1 >= capacity) {
            char *grown = (char *)realloc(data, capacity + 1);
            if (grown == NULL) {
                free(data);
                return;
            }
            data = grown;
        }
        data[length++] = '\0';
    }

    size_t count = 0;
    for (size_t i = 0; i < length; i++) {
        if (data[i] == '\0') {
            count++;
        }
    }
    char **vector = (char **)malloc((count + 1) * sizeof(char *));
    if (vector == NULL) {
        free(data);
        return;
    }

    size_t index = 0;
    size_t start = 0;
    for (size_t i = 0; i < length; i++) {
        if (data[i] == '\0') {
            vector[index++] = data + start;
            start = i + 1;
        }
    }
    vector[index] = NULL;

    g_args_data = data;
    g_args = vector;
    g_args_count = (int64_t)index;
}

int64_t cutx_argc(void) {
    load_args();
    return g_args_count;
}

const char *cutx_arg(int64_t index) {
    load_args();
    if (index < 0 || index >= g_args_count) {
        return "";
    }
    return g_args[index];
}

/* ------------------------------------------------------------------------- */
/* Raw input                                                                 */

static FILE *g_in = NULL;
static int64_t g_read_errno = 0;

int64_t cutx_open_stdin(void) {
    if (g_in != NULL && g_in != stdin) {
        (void)fclose(g_in);
    }
    g_in = stdin;
    g_read_errno = 0;
    clearerr(g_in);
    return 0;
}

int64_t cutx_open(const char *path, int64_t *error_out) {
    if (g_in != NULL && g_in != stdin) {
        (void)fclose(g_in);
    }
    g_in = NULL;
    g_read_errno = 0;

    if (path == NULL) {
        if (error_out != NULL) {
            *error_out = EINVAL;
        }
        return -1;
    }
    FILE *stream = fopen(path, "rb");
    if (stream == NULL) {
        if (error_out != NULL) {
            *error_out = (int64_t)errno;
        }
        return -1;
    }
    g_in = stream;
    return 0;
}

int64_t cutx_getc(void) {
    if (g_in == NULL) {
        return -1;
    }
    errno = 0;
    int c = getc(g_in);
    if (c == EOF) {
        if (ferror(g_in)) {
            if (errno != 0) {
                g_read_errno = (int64_t)errno;
            } else if (g_read_errno == 0) {
                g_read_errno = EIO;
            }
        }
        return -1;
    }
    return (int64_t)(unsigned char)c;
}

void cutx_ungetc(int64_t c) {
    if (g_in != NULL && c >= 0 && c <= 255) {
        (void)ungetc((int)c, g_in);
    }
}

int64_t cutx_stream_error(void) {
    if (g_in == NULL || !ferror(g_in)) {
        return 0;
    }
    return g_read_errno != 0 ? g_read_errno : (int64_t)EIO;
}

void cutx_clear_stdin(void) {
    if (g_in == stdin) {
        clearerr(stdin);
        g_read_errno = 0;
    }
}

int64_t cutx_close(int64_t *error_out) {
    if (g_in == NULL) {
        return 0;
    }
    FILE *stream = g_in;
    g_in = NULL;
    if (fclose(stream) != 0) {
        if (error_out != NULL) {
            *error_out = (int64_t)errno;
        }
        return -1;
    }
    return 0;
}

int64_t cutx_close_stdin(int64_t *error_out) {
    if (g_in == stdin) {
        g_in = NULL;
    }
    if (fclose(stdin) != 0) {
        if (error_out != NULL) {
            *error_out = (int64_t)errno;
        }
        return -1;
    }
    return 0;
}

/* ------------------------------------------------------------------------- */
/* Buffered raw output                                                       */

#define CUTX_OUT_CAPACITY 65536
static unsigned char g_out_buf[CUTX_OUT_CAPACITY];
static size_t g_out_len = 0;
static int64_t g_out_errno = 0;

static int flush_out_buffer(void) {
    size_t offset = 0;
    while (offset < g_out_len) {
        ssize_t written = write(STDOUT_FILENO, g_out_buf + offset,
                                g_out_len - offset);
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            g_out_errno = (int64_t)errno;
            g_out_len = 0;
            return -1;
        }
        if (written == 0) {
            g_out_errno = (int64_t)EIO;
            g_out_len = 0;
            return -1;
        }
        offset += (size_t)written;
    }
    g_out_len = 0;
    return 0;
}

void cutx_out_byte(int64_t byte) {
    if (g_out_errno != 0) {
        return;
    }
    if (g_out_len == sizeof g_out_buf) {
        if (flush_out_buffer() != 0) {
            return;
        }
    }
    g_out_buf[g_out_len++] = (unsigned char)byte;
}

void cutx_out_bytes(const char *text, int64_t length) {
    if (text == NULL || length <= 0 || g_out_errno != 0) {
        return;
    }
    for (int64_t i = 0; i < length; i++) {
        cutx_out_byte((unsigned char)text[i]);
    }
}

int64_t cutx_out_flush(void) {
    if (g_out_errno != 0) {
        return g_out_errno;
    }
    if (flush_out_buffer() != 0) {
        return g_out_errno;
    }
    return 0;
}

const char *cutx_strerror(int64_t error_number) {
    const char *message = strerror((int)error_number);
    return message != NULL ? message : "Unknown error";
}
