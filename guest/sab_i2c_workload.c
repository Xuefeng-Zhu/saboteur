#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifdef __QNX__
#include <devctl.h>
#include <hw/i2c.h>
#endif

enum { EEPROM_SIZE = 256, EEPROM_ADDR = 0x50, MAX_CHUNK = 32 };

struct bus {
    int fd;
    int sim;
    unsigned addr;
    uint64_t flip_remaining;
    uint8_t eeprom[EEPROM_SIZE];
};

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

static int transfer(struct bus *bus, uint8_t reg, uint8_t *data, size_t size,
                    int writing)
{
    if (bus->sim) {
        if (bus->addr != EEPROM_ADDR)
            return ENXIO;
        for (size_t i = 0; i < size; ++i) {
            uint8_t *cell = &bus->eeprom[(uint8_t)(reg + i)];
            if (writing) {
                *cell = data[i];
            } else {
                data[i] = *cell;
                if (bus->flip_remaining && --bus->flip_remaining == 0)
                    data[i] ^= 1;
            }
        }
        return 0;
    }

#ifdef __QNX__
    if (writing) {
        struct {
            i2c_send_t h;
            uint8_t buf[MAX_CHUNK + 1];
        } msg = {0};
        msg.h.slave.addr = bus->addr;
        msg.h.slave.fmt = I2C_ADDRFMT_7BIT;
        msg.h.len = size + 1;
        msg.h.stop = 1;
        msg.buf[0] = reg;
        memcpy(msg.buf + 1, data, size);
        return devctl(bus->fd, DCMD_I2C_SEND, &msg,
                      sizeof(msg.h) + size + 1, NULL);
    }

    struct {
        i2c_sendrecv_t h;
        uint8_t buf[MAX_CHUNK];
    } msg = {0};
    msg.h.slave.addr = bus->addr;
    msg.h.slave.fmt = I2C_ADDRFMT_7BIT;
    msg.h.send_len = 1;
    msg.h.recv_len = size;
    msg.h.stop = 1;
    msg.buf[0] = reg;
    int rc = devctl(bus->fd, DCMD_I2C_SENDRECV, &msg, sizeof(msg.h) + size, NULL);
    if (rc == 0)
        memcpy(data, msg.buf, size);
    return rc;
#else
    return ENOSYS;
#endif
}

static double monotonic_ms(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == -1) {
        perror("clock_gettime");
        exit(EXIT_FAILURE);
    }
    return (double)ts.tv_sec * 1000 + (double)ts.tv_nsec / 1000000;
}

static struct {
    size_t count;
    size_t capacity;
    double max_ms;
    double *samples;
} latency;

static void record_latency(double ms)
{
    if (latency.count == latency.capacity) {
        size_t limit = SIZE_MAX / sizeof(*latency.samples);
        size_t capacity = latency.capacity ? latency.capacity * 2 : 256;
        if (capacity > limit)
            capacity = limit;
        double *samples = capacity > latency.capacity
            ? realloc(latency.samples, capacity * sizeof(*samples)) : NULL;
        if (!samples) {
            fputs("sab_i2c_workload: cannot allocate latency samples\n", stderr);
            exit(EXIT_FAILURE);
        }
        latency.samples = samples;
        latency.capacity = capacity;
    }
    latency.samples[latency.count++] = ms;
    if (ms > latency.max_ms)
        latency.max_ms = ms;
}

static int compare_latency(const void *left, const void *right)
{
    double a = *(const double *)left;
    double b = *(const double *)right;
    return (a > b) - (a < b);
}

static void print_latency(void)
{
    double median = 0;
    if (latency.count) {
        qsort(latency.samples, latency.count, sizeof(*latency.samples), compare_latency);
        median = (latency.samples[(latency.count - 1) / 2] +
                  latency.samples[latency.count / 2]) / 2;
    }
    printf("SAB LAT ops=%zu max_ms=%.3f p50_ms=%.3f\n",
           latency.count, latency.max_ms, median);
    free(latency.samples);
}

static int open_device(const char *dev, uint64_t iter, uint64_t block,
                       uint64_t hb_ms, uint64_t *last_hb)
{
    for (;;) {
        int fd = open(dev, O_RDWR);
        if (fd >= 0)
            return fd;
        printf("SAB IOERR iter=0 blk=0 errno=%d op=open\n", errno);

        uint64_t retry_at = clock_ms(CLOCK_MONOTONIC) + 500;
        for (;;) {
            heartbeat(iter, block, hb_ms, last_hb);
            uint64_t now = clock_ms(CLOCK_MONOTONIC);
            if (now >= retry_at)
                break;
            uint64_t delay = retry_at - now;
            uint64_t since_hb = now - *last_hb;
            if (hb_ms && since_hb < hb_ms && hb_ms - since_hb < delay)
                delay = hb_ms - since_hb;
            struct timespec pause = {0, (long)delay * 1000000L};
            nanosleep(&pause, NULL);
        }
    }
}

static int parse_number(const char *arg, uint64_t *value)
{
    char *end;
    if (arg[0] < '0' || arg[0] > '9')
        return 0;
    errno = 0;
    uintmax_t parsed = strtoumax(arg, &end, 0);
    if (errno || *end || parsed > UINT64_MAX)
        return 0;
    *value = (uint64_t)parsed;
    return 1;
}

int main(int argc, char **argv)
{
    struct bus bus = {.fd = -1, .addr = EEPROM_ADDR};
    const char *dev = "/dev/i2c1";
    uint64_t addr = EEPROM_ADDR, iters = 0, blocks = 16, chunk = 16;
    uint64_t seed = 0, hb_ms = 500, last_hb = UINT64_MAX;
    struct {
        const char *name;
        uint64_t *value;
    } options[] = {
        {"--addr", &addr}, {"--iters", &iters}, {"--blocks", &blocks},
        {"--chunk", &chunk}, {"--seed", &seed}, {"--hb-ms", &hb_ms},
        {"--sim-flip", &bus.flip_remaining},
    };

    for (int i = 1; i < argc; ++i) {
        if (strcmp(argv[i], "--sim") == 0) {
            bus.sim = 1;
        } else if (strcmp(argv[i], "--dev") == 0 && i + 1 < argc) {
            dev = argv[++i];
        } else {
            size_t j = 0;
            while (j < sizeof(options) / sizeof(options[0]) &&
                   strcmp(argv[i], options[j].name) != 0)
                ++j;
            if (j == sizeof(options) / sizeof(options[0]) || i + 1 == argc ||
                !parse_number(argv[++i], options[j].value))
                goto usage;
        }
    }
    if (addr > 0x7f || chunk == 0 || chunk > MAX_CHUNK)
        goto usage;
    bus.addr = (unsigned)addr;
#ifndef __QNX__
    if (!bus.sim) {
        fprintf(stderr, "sab_i2c_workload: --sim is required outside QNX\n");
        return 2;
    }
#endif

    setvbuf(stdout, NULL, _IOLBF, 0);
    uint64_t iter;
    for (iter = 0; iters == 0 || iter < iters; ++iter) {
        uint64_t ioerr = 0, corrupt = 0;
        uint32_t crc = UINT32_MAX;
        for (uint64_t block = 0; block < blocks; ++block) {
            uint8_t reg = (uint8_t)(block * chunk);
            uint8_t expected[MAX_CHUNK], actual[MAX_CHUNK];
            heartbeat(iter, block, hb_ms, &last_hb);
            if (!bus.sim && bus.fd < 0)
                bus.fd = open_device(dev, iter, block, hb_ms, &last_hb);

            pattern(expected, chunk, seed, iter, block);
            const char *op = "write";
            double start = iters ? monotonic_ms() : 0;
            int rc = transfer(&bus, reg, expected, chunk, 1);
            if (iters)
                record_latency(monotonic_ms() - start);
            if (rc == 0) {
                heartbeat(iter, block, hb_ms, &last_hb);
                op = "read";
                start = iters ? monotonic_ms() : 0;
                rc = transfer(&bus, reg, actual, chunk, 0);
                if (iters)
                    record_latency(monotonic_ms() - start);
            }
            if (rc != 0) {
                printf("SAB IOERR iter=%" PRIu64 " blk=%" PRIu64 " errno=%d op=%s\n",
                       iter, block, rc, op);
                ++ioerr;
                if (bus.fd >= 0) {
                    close(bus.fd);
                    bus.fd = -1;
                }
                continue;
            }

            crc = crc32(crc, actual, chunk);
            unsigned mismatches = 0;
            for (size_t i = 0; i < chunk; ++i) {
                if (expected[i] == actual[i])
                    continue;
                if (mismatches++ < 8)
                    printf("SAB CORRUPT iter=%" PRIu64 " blk=%" PRIu64
                           " off=%zu exp=%02x got=%02x\n",
                           iter, block, i, (unsigned)expected[i], (unsigned)actual[i]);
            }
            corrupt += mismatches;
        }
        if (ioerr || corrupt)
            printf("SAB ITER bad iter=%" PRIu64 " ioerr=%" PRIu64 " corrupt=%" PRIu64 "\n",
                   iter, ioerr, corrupt);
        else
            printf("SAB ITER ok iter=%" PRIu64 " crc=%08" PRIx32 "\n",
                   iter, crc ^ UINT32_MAX);
    }

    if (bus.fd >= 0)
        close(bus.fd);
    print_latency();
    printf("SAB DONE iters=%" PRIu64 "\n", iter);
    return 0;

usage:
    fprintf(stderr, "Usage: sab_i2c_workload [--dev PATH] [--addr ADDR] [--iters N]"
                    " [--blocks B] [--chunk C] [--seed S] [--hb-ms M] [--sim]\n");
    return 2;
}
