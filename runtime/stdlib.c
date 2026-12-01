/*
 * Native support for the Vaca standard library.
 *
 * These helpers cover platform details that are awkward to express in emitted
 * LLVM IR: directory entry layout, monotonic clocks, sleeping, and a small
 * process-local random generator. The file deliberately has no dependency on
 * the precise-GC runtime so it can be linked in both --gc modes.
 */
#define _POSIX_C_SOURCE 200809L

#include <dirent.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

static int skip_directory_entry(const char *name) {
    return name[0] == '.' &&
           (name[1] == '\0' || (name[1] == '.' && name[2] == '\0'));
}

int64_t vaca_std_fs_dir_count(const char *path) {
    DIR *directory = opendir(path);
    if (directory == NULL) {
        return -1;
    }
    int64_t count = 0;
    errno = 0;
    for (;;) {
        struct dirent *entry = readdir(directory);
        if (entry == NULL) {
            if (errno != 0) {
                closedir(directory);
                return -2;
            }
            break;
        }
        if (!skip_directory_entry(entry->d_name)) {
            ++count;
        }
    }
    if (closedir(directory) != 0) {
        return -2;
    }
    return count;
}

int64_t vaca_std_fs_dir_name(
    const char *path,
    int64_t wanted,
    char *buffer,
    int64_t capacity
) {
    if (wanted < 0 || buffer == NULL || capacity <= 0) {
        return 2;
    }
    DIR *directory = opendir(path);
    if (directory == NULL) {
        return 1;
    }
    int64_t index = 0;
    errno = 0;
    for (;;) {
        struct dirent *entry = readdir(directory);
        if (entry == NULL) {
            int status = errno != 0 ? 4 : 2;
            closedir(directory);
            return status;
        }
        if (skip_directory_entry(entry->d_name)) {
            continue;
        }
        if (index == wanted) {
            size_t length = strlen(entry->d_name);
            if (length >= (size_t)capacity) {
                closedir(directory);
                return 3;
            }
            memcpy(buffer, entry->d_name, length + 1);
            closedir(directory);
            return 0;
        }
        ++index;
    }
}

int64_t vaca_std_fs_exists(const char *path) {
    if (path == NULL) {
        return 0;
    }
    return access(path, F_OK) == 0 ? 1 : 0;
}

int64_t vaca_std_fs_remove(const char *path) {
    if (path == NULL) {
        return 1;
    }
    return unlink(path) == 0 ? 0 : 1;
}

int64_t vaca_std_fs_rename(const char *from, const char *to) {
    if (from == NULL || to == NULL) {
        return 1;
    }
    return rename(from, to) == 0 ? 0 : 1;
}

int64_t vaca_std_fs_append(const char *path, const char *contents) {
    if (path == NULL || contents == NULL) {
        return 1;
    }
    FILE *file = fopen(path, "ab");
    if (file == NULL) {
        return 1;
    }
    size_t length = strlen(contents);
    int ok = fwrite(contents, 1, length, file) == length;
    if (fclose(file) != 0) {
        ok = 0;
    }
    return ok ? 0 : 2;
}

int64_t vaca_std_fs_mkdir(const char *path) {
    if (path == NULL) {
        return 1;
    }
    return mkdir(path, 0777) == 0 ? 0 : 1;
}

int64_t vaca_std_fs_rmdir(const char *path) {
    if (path == NULL) {
        return 1;
    }
    return rmdir(path) == 0 ? 0 : 1;
}

int64_t vaca_std_env_var(const char *name, const char **out) {
    if (name == NULL || out == NULL) {
        return 0;
    }
    const char *value = getenv(name);
    if (value == NULL) {
        return 0;
    }
    *out = value;
    return 1;
}

int64_t vaca_std_current_dir(char *buffer, int64_t capacity) {
    if (buffer == NULL || capacity <= 0) {
        return 1;
    }
    if (getcwd(buffer, (size_t)capacity) != NULL) {
        return 0;
    }
    return errno == ERANGE ? 2 : 1;
}

int64_t vaca_std_write_err(const char *value) {
    if (value == NULL) {
        return 1;
    }
    size_t length = strlen(value);
    return fwrite(value, 1, length, stderr) == length ? 0 : 1;
}

int64_t vaca_std_flush(void) {
    return fflush(stdout) == 0 ? 0 : 1;
}

int64_t vaca_std_monotonic_millis(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
        return 0;
    }
    return (int64_t)now.tv_sec * 1000 + (int64_t)(now.tv_nsec / 1000000);
}

void vaca_std_sleep_millis(int64_t milliseconds) {
    if (milliseconds <= 0) {
        return;
    }
    struct timespec request;
    request.tv_sec = (time_t)(milliseconds / 1000);
    request.tv_nsec = (long)((milliseconds % 1000) * 1000000);
    while (nanosleep(&request, &request) != 0 && errno == EINTR) {
    }
}

static uint64_t random_state;
static int random_seeded;

static void seed_random(void) {
    uint64_t seed = 0x9e3779b97f4a7c15ULL;
    struct timespec now;
    if (clock_gettime(CLOCK_REALTIME, &now) == 0) {
        seed ^= (uint64_t)now.tv_sec;
        seed ^= (uint64_t)now.tv_nsec << 32;
    }
    seed ^= (uint64_t)getpid() << 16;
    seed ^= (uint64_t)(uintptr_t)&random_state;
    if (seed == 0) {
        seed = 0x9e3779b97f4a7c15ULL;
    }
    random_state = seed;
    random_seeded = 1;
}

static uint64_t next_random(void) {
    if (!random_seeded) {
        seed_random();
    }
    uint64_t value = random_state;
    value ^= value >> 12;
    value ^= value << 25;
    value ^= value >> 27;
    random_state = value;
    return value * 2685821657736338717ULL;
}

int64_t vaca_std_random_i64(void) {
    return (int64_t)next_random();
}
