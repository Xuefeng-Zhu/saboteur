#define _POSIX_C_SOURCE 200809L
#define _FILE_OFFSET_BITS 64

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static uint64_t mix(uint64_t value)
{
    value = (value ^ (value >> 30)) * UINT64_C(0xbf58476d1ce4e5b9);
    value = (value ^ (value >> 27)) * UINT64_C(0x94d049bb133111eb);
    return value ^ (value >> 31);
}

static void pattern(unsigned char *data, size_t size, uint64_t seed,
                    uint64_t sector)
{
    const uint64_t step = UINT64_C(0x9e3779b97f4a7c15);
    uint64_t state = mix(mix(mix(seed + step)) ^ sector);
    uint64_t word = 0;

    for (size_t i = 0; i < size; ++i) {
        if (i % 8 == 0) {
            state += step;
            word = mix(state);
        }
        data[i] = (unsigned char)word;
        word >>= 8;
    }
}

static uint32_t crc32(uint32_t crc, const unsigned char *data, size_t size)
{
    for (size_t i = 0; i < size; ++i) {
        crc ^= data[i];
        for (unsigned bit = 0; bit < 8; ++bit)
            crc = (crc >> 1) ^ ((crc & 1) ? UINT32_C(0xedb88320) : 0);
    }
    return crc;
}

static void io_error(const char *op, uint64_t block)
{
    printf("SAB IOERR iter=0 blk=%" PRIu64 " errno=%d op=%s\n",
           block, errno, op);
}

static int heartbeat(uint64_t block, uint64_t *last)
{
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) == -1)
        return -1;
    uint64_t ms = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
    if (*last == UINT64_MAX || ms - *last >= 1000) {
        *last = ms;
        if (clock_gettime(CLOCK_REALTIME, &now) == -1)
            return -1;
        ms = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
        printf("SAB HB t=%" PRIu64 " iter=0 blk=%" PRIu64 "\n", ms, block);
    }
    return 0;
}

static int transfer(int fd, unsigned char *data, size_t size, off_t offset,
                    int writing)
{
    size_t done = 0;
    while (done < size) {
        ssize_t count = writing
            ? pwrite(fd, data + done, size - done, offset + (off_t)done)
            : pread(fd, data + done, size - done, offset + (off_t)done);
        if (count < 0 && errno == EINTR)
            continue;
        if (count <= 0) {
            if (count == 0)
                errno = EIO;
            return -1;
        }
        done += (size_t)count;
    }
    return 0;
}

static int parse_number(const char *text, uint64_t *value)
{
    char *end;
    if (*text < '0' || *text > '9')
        return -1;
    errno = 0;
    uintmax_t number = strtoumax(text, &end, 10);
    if (errno || *end || number > UINT64_MAX)
        return -1;
    *value = (uint64_t)number;
    return 0;
}

int main(int argc, char **argv)
{
    const char *path = NULL;
    uint64_t seed = 0, sector = 0, sectors = 0, block_bytes = 512;
    int have_seed = 0, have_sector = 0;

    setvbuf(stdout, NULL, _IOLBF, 0);

    if (argc < 2)
        goto usage;
    int write_only = strcmp(argv[1], "write") == 0;
    int verify_only = strcmp(argv[1], "verify") == 0;
    if (!write_only && !verify_only && strcmp(argv[1], "write-verify") != 0)
        goto usage;

    for (int i = 2; i < argc; i += 2) {
        const char *option = argv[i];
        uint64_t *value;

        if (i + 1 == argc)
            goto usage;
        if (strcmp(option, "--dev") == 0) {
            path = argv[i + 1];
            continue;
        }
        if (strcmp(option, "--seed") == 0) {
            value = &seed;
            have_seed = 1;
        } else if (strcmp(option, "--sector") == 0) {
            value = &sector;
            have_sector = 1;
        } else if (strcmp(option, "--sectors") == 0) {
            value = &sectors;
        } else if (strcmp(option, "--block-bytes") == 0) {
            value = &block_bytes;
        } else {
            goto usage;
        }
        if (parse_number(argv[i + 1], value) == -1)
            goto usage;
    }

    if (!path || !*path || !have_seed || !have_sector || !sectors ||
        !block_bytes || block_bytes > SIZE_MAX || block_bytes > SSIZE_MAX)
        goto usage;
    uint64_t sector_limit = INT64_MAX / block_bytes;
    if (sector >= sector_limit || sectors > sector_limit - sector)
        goto usage;

    int status = EXIT_FAILURE;
    int fd = -1;
    size_t size = (size_t)block_bytes;
    unsigned char *expected = malloc(size);
    unsigned char *actual = write_only ? NULL : malloc(size);
    if (!expected || (!write_only && !actual)) {
        io_error("malloc", 0);
        goto done;
    }

    fd = open(path, verify_only ? O_RDONLY : O_RDWR);
    if (fd == -1) {
        io_error("open", 0);
        goto done;
    }

    uint64_t last_hb = UINT64_MAX;
    if (!verify_only) {
        for (uint64_t i = 0; i < sectors; ++i) {
            if (heartbeat(i, &last_hb) == -1) {
                io_error("clock_gettime", i);
                goto done;
            }
            pattern(expected, size, seed, sector + i);
            if (transfer(fd, expected, size, (off_t)((sector + i) * block_bytes), 1) == -1) {
                io_error("write", i);
                goto done;
            }
        }
        if (fsync(fd) == -1) {
            io_error("fsync", sectors - 1);
            goto done;
        }
        printf("SAB RAW WRITE ok seed=%" PRIu64 " sector=%" PRIu64 " sectors=%" PRIu64 "\n",
               seed, sector, sectors);
    }

    int clean = 1;
    if (!write_only) {
        uint32_t crc = UINT32_MAX;
        for (uint64_t i = 0; i < sectors; ++i) {
            uint64_t offset = (sector + i) * block_bytes;
            if (heartbeat(i, &last_hb) == -1) {
                io_error("clock_gettime", i);
                goto done;
            }
            if (transfer(fd, actual, size, (off_t)offset, 0) == -1) {
                io_error("read", i);
                goto done;
            }
            crc = crc32(crc, actual, size);
            pattern(expected, size, seed, sector + i);
            if (memcmp(expected, actual, size) != 0) {
                printf("SAB CORRUPT iter=0 blk=%" PRIu64 " off=%" PRIu64
                       " exp=%08" PRIx32 " got=%08" PRIx32 "\n",
                       i, offset, crc32(UINT32_MAX, expected, size) ^ UINT32_MAX,
                       crc32(UINT32_MAX, actual, size) ^ UINT32_MAX);
                clean = 0;
            }
        }
        if (clean)
            printf("SAB ITER ok iter=0 crc=%08" PRIx32 "\n", crc ^ UINT32_MAX);
    }
    status = clean ? EXIT_SUCCESS : EXIT_FAILURE;

done:
    if (fd != -1 && close(fd) == -1) {
        io_error("close", 0);
        status = EXIT_FAILURE;
    }
    free(actual);
    free(expected);
    printf("SAB DONE iters=1\n");
    return status;

usage:
    fprintf(stderr, "Usage: %s {write|verify|write-verify} --dev PATH"
                    " --seed N --sector S --sectors K [--block-bytes 512]\n", argv[0]);
    return EXIT_FAILURE;
}
