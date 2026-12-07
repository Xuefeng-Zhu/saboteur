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
                    uint64_t iter, uint64_t block)
{
    const uint64_t step = UINT64_C(0x9e3779b97f4a7c15);
    uint64_t state = mix(mix(mix(seed + step) ^ iter) ^ block);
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

static uint32_t first_word(const unsigned char *data, size_t size)
{
    uint32_t word = 0;
    for (size_t i = 0; i < size && i < 4; ++i)
        word |= (uint32_t)data[i] << (8 * i);
    return word;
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

static uint64_t clock_ms(clockid_t clock_id)
{
    struct timespec now;
    if (clock_gettime(clock_id, &now) == -1) {
        perror("clock_gettime");
        exit(EXIT_FAILURE);
    }
    return (uint64_t)now.tv_sec * 1000 + (uint64_t)now.tv_nsec / 1000000;
}

static void heartbeat(uint64_t iter, uint64_t block, uint64_t interval,
                      uint64_t *last)
{
    uint64_t now = clock_ms(CLOCK_MONOTONIC);
    if (*last == UINT64_MAX || now - *last >= interval) {
        printf("SAB HB t=%" PRIu64 " iter=%" PRIu64 " blk=%" PRIu64 "\n",
               clock_ms(CLOCK_REALTIME), iter, block);
        *last = now;
    }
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
    const char *path = "/sab/pat";
    uint64_t seed = 0, block_bytes = 4096, blocks = 256, iters = 0, hb_ms = 1000;
    uint64_t last_hb = UINT64_MAX;
    int sync_writes = 0;
    int verify_only = 0;

    setvbuf(stdout, NULL, _IOLBF, 0);

    for (int i = 1; i < argc; ++i) {
        const char *option = argv[i];
        uint64_t *value;

        if (strcmp(option, "--fsync") == 0) {
            sync_writes = 1;
            continue;
        }
        if (strcmp(option, "--verify-only") == 0) {
            verify_only = 1;
            continue;
        }
        if (++i == argc)
            goto usage;
        if (strcmp(option, "--path") == 0) {
            path = argv[i];
            continue;
        }
        if (strcmp(option, "--seed") == 0)
            value = &seed;
        else if (strcmp(option, "--block-bytes") == 0)
            value = &block_bytes;
        else if (strcmp(option, "--blocks") == 0)
            value = &blocks;
        else if (strcmp(option, "--iters") == 0)
            value = &iters;
        else if (strcmp(option, "--hb-ms") == 0)
            value = &hb_ms;
        else
            goto usage;
        if (parse_number(argv[i], value) == -1)
            goto usage;
    }

    if (!block_bytes || block_bytes > SIZE_MAX || block_bytes > SSIZE_MAX ||
        !blocks || blocks > INT64_MAX / block_bytes)
        goto usage;

    size_t size = (size_t)block_bytes;
    unsigned char *expected = malloc(size);
    unsigned char *actual = malloc(size);
    if (!expected || !actual) {
        perror("malloc");
        free(actual);
        free(expected);
        return EXIT_FAILURE;
    }

    int fd = open(path, verify_only ? O_RDONLY : (O_RDWR | O_CREAT), 0666);
    if (fd == -1) {
        perror(path);
        free(actual);
        free(expected);
        return EXIT_FAILURE;
    }

    uint64_t iter;
    for (iter = 0; !iters || iter < iters; ++iter) {
        uint32_t crc = UINT32_MAX;
        int clean = 1;
        uint64_t block;

        if (!verify_only) {
            for (block = 0; block < blocks; ++block) {
                heartbeat(iter, block, hb_ms, &last_hb);
                pattern(expected, size, seed, iter, block);
                if (transfer(fd, expected, size, (off_t)(block * block_bytes), 1) == -1 ||
                    (sync_writes && fsync(fd) == -1)) {
                    printf("SAB IOERR iter=%" PRIu64 " blk=%" PRIu64 " errno=%d op=write\n",
                           iter, block, errno);
                    break;
                }
            }
            if (block != blocks)
                continue;
        }

        for (block = 0; block < blocks; ++block) {
            uint64_t offset = block * block_bytes;
            heartbeat(iter, block, hb_ms, &last_hb);
            if (transfer(fd, actual, size, (off_t)offset, 0) == -1) {
                printf("SAB IOERR iter=%" PRIu64 " blk=%" PRIu64 " errno=%d op=read\n",
                       iter, block, errno);
                break;
            }
            crc = crc32(crc, actual, size);
            pattern(expected, size, seed, iter, block);
            if (memcmp(expected, actual, size) != 0) {
                printf("SAB CORRUPT iter=%" PRIu64 " blk=%" PRIu64 " off=%" PRIu64
                       " exp=%08" PRIx32 " got=%08" PRIx32 "\n",
                       iter, block, offset, first_word(expected, size),
                       first_word(actual, size));
                clean = 0;
            }
        }
        if (block == blocks && clean)
            printf("SAB ITER ok iter=%" PRIu64 " crc=%08" PRIx32 "\n",
                   iter, crc ^ UINT32_MAX);
    }

    close(fd);
    free(actual);
    free(expected);
    printf("SAB DONE iters=%" PRIu64 "\n", iter);
    return EXIT_SUCCESS;

usage:
    fprintf(stderr, "Usage: %s [--path P] [--seed N] [--block-bytes B] [--blocks K]"
                    " [--iters I] [--hb-ms M] [--fsync] [--verify-only]\n", argv[0]);
    return EXIT_FAILURE;
}
