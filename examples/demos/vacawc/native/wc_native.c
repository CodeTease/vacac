#define _XOPEN_SOURCE 700

#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <langinfo.h>
#include <locale.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <wchar.h>
#include <wctype.h>

/*
 * Small native support layer for the Vaca wc implementation.
 *
 * It deliberately contains no counting logic: it only provides locale-aware
 * character classification, byte-stream I/O wrappers with errno reporting,
 * stat() size queries, and a NUL-separated name reader for --files0-from.
 */

static int g_utf8_locale = 0;

int64_t wcx_init(void) {
    if (setlocale(LC_CTYPE, "") == NULL) {
        (void)setlocale(LC_CTYPE, "C");
    }
    const char *codeset = nl_langinfo(CODESET);
    g_utf8_locale = (MB_CUR_MAX > 1 && codeset != NULL &&
                     (strcmp(codeset, "UTF-8") == 0 ||
                      strcmp(codeset, "UTF8") == 0));
    return g_utf8_locale ? 1 : 0;
}

int64_t wcx_is_print(int64_t codepoint) {
    return iswprint((wint_t)codepoint) != 0 ? 1 : 0;
}

int64_t wcx_is_space(int64_t codepoint) {
    return iswspace((wint_t)codepoint) != 0 ? 1 : 0;
}

int64_t wcx_width(int64_t codepoint) {
    return (int64_t)wcwidth((wchar_t)codepoint);
}

int64_t wcx_byte_is_print(int64_t byte) {
    return isprint((unsigned char)byte) != 0 ? 1 : 0;
}

int64_t wcx_byte_is_space(int64_t byte) {
    return isspace((unsigned char)byte) != 0 ? 1 : 0;
}

int64_t wcx_open(const char *path, int64_t *error_out) {
    int fd;
    do {
        fd = open(path, O_RDONLY);
    } while (fd < 0 && errno == EINTR);
    if (fd < 0) {
        *error_out = (int64_t)errno;
        return -1;
    }
    return (int64_t)fd;
}

int64_t wcx_read(int64_t fd, void *buffer, int64_t count, int64_t *error_out) {
    ssize_t n;
    do {
        n = read((int)fd, buffer, (size_t)count);
    } while (n < 0 && errno == EINTR);
    if (n < 0) {
        *error_out = (int64_t)errno;
        return -1;
    }
    return (int64_t)n;
}

int64_t wcx_close(int64_t fd, int64_t *error_out) {
    if (close((int)fd) != 0) {
        *error_out = (int64_t)errno;
        return -1;
    }
    return 0;
}

const char *wcx_strerror(int64_t error_number) {
    const char *message = strerror((int)error_number);
    return message != NULL ? message : "Unknown error";
}

int64_t wcx_regular_size(const char *path, int64_t *is_regular) {
    struct stat information;
    if (stat(path, &information) != 0) {
        *is_regular = -1;
        return 0;
    }
    if (S_ISREG(information.st_mode)) {
        *is_regular = 1;
        return (int64_t)information.st_size;
    }
    *is_regular = 0;
    return 0;
}

int64_t wcx_fd_regular_size(int64_t fd, int64_t *is_regular) {
    struct stat information;
    if (fstat((int)fd, &information) != 0) {
        *is_regular = -1;
        return 0;
    }
    if (S_ISREG(information.st_mode)) {
        *is_regular = 1;
        return (int64_t)information.st_size;
    }
    *is_regular = 0;
    return 0;
}

/* State for reading NUL-terminated names from a --files0-from source. */
typedef struct {
    int fd;
    int owns_fd;
    unsigned char buffer[4096];
    size_t position;
    size_t length;
    char *name;
    size_t name_length;
    size_t name_capacity;
    int eof;
} WcxNames;

static WcxNames g_names = {-1, 0, {0}, 0, 0, NULL, 0, 0, 0};

static void wcx_names_release(void) {
    if (g_names.owns_fd && g_names.fd >= 0) {
        (void)close(g_names.fd);
    }
    free(g_names.name);
    g_names.fd = -1;
    g_names.owns_fd = 0;
    g_names.position = 0;
    g_names.length = 0;
    g_names.name = NULL;
    g_names.name_length = 0;
    g_names.name_capacity = 0;
    g_names.eof = 0;
}

static int wcx_name_push(unsigned char byte) {
    if (g_names.name_length + 1 >= g_names.name_capacity) {
        size_t new_capacity = g_names.name_capacity == 0
                                  ? 64
                                  : g_names.name_capacity * 2;
        if (new_capacity <= g_names.name_length) {
            new_capacity = g_names.name_length + 64;
        }
        char *grown = (char *)realloc(g_names.name, new_capacity);
        if (grown == NULL) {
            errno = ENOMEM;
            return -1;
        }
        g_names.name = grown;
        g_names.name_capacity = new_capacity;
    }
    g_names.name[g_names.name_length++] = (char)byte;
    return 0;
}

int64_t wcx_names_open(const char *path, int64_t *error_out) {
    wcx_names_release();
    if (path != NULL && strcmp(path, "-") == 0) {
        g_names.fd = STDIN_FILENO;
        g_names.owns_fd = 0;
        return 0;
    }
    int fd;
    do {
        fd = open(path, O_RDONLY);
    } while (fd < 0 && errno == EINTR);
    if (fd < 0) {
        *error_out = (int64_t)errno;
        return -1;
    }
    g_names.fd = fd;
    g_names.owns_fd = 1;
    return 0;
}

/*
 * Return 1 with *out set to the next NUL-terminated name, 0 at clean EOF, or
 * -1 on a read/allocation error with *error_out set to errno.  An unterminated
 * final name is returned as a token, matching coreutils' --files0-from reader.
 */
int64_t wcx_names_next(const char **out, int64_t *error_out) {
    if (g_names.fd < 0) {
        *error_out = EBADF;
        return -1;
    }
    g_names.name_length = 0;
    for (;;) {
        if (g_names.position >= g_names.length) {
            if (g_names.eof) {
                if (g_names.name_length == 0) {
                    return 0;
                }
                if (wcx_name_push(0) != 0) {
                    *error_out = (int64_t)errno;
                    return -1;
                }
                *out = g_names.name;
                return 1;
            }
            ssize_t n;
            do {
                n = read(g_names.fd, g_names.buffer, sizeof g_names.buffer);
            } while (n < 0 && errno == EINTR);
            if (n < 0) {
                *error_out = (int64_t)errno;
                return -1;
            }
            if (n == 0) {
                g_names.eof = 1;
                if (g_names.name_length == 0) {
                    return 0;
                }
                if (wcx_name_push(0) != 0) {
                    *error_out = (int64_t)errno;
                    return -1;
                }
                *out = g_names.name;
                return 1;
            }
            g_names.position = 0;
            g_names.length = (size_t)n;
        }
        unsigned char byte = g_names.buffer[g_names.position++];
        if (byte == 0) {
            if (wcx_name_push(0) != 0) {
                *error_out = (int64_t)errno;
                return -1;
            }
            *out = g_names.name;
            return 1;
        }
        if (wcx_name_push(byte) != 0) {
            *error_out = (int64_t)errno;
            return -1;
        }
    }
}

void wcx_names_close(void) {
    wcx_names_release();
}
